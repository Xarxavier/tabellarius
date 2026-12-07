//! The mail engine: accounts, sync, actions and calendar, behind one object the desktop app
//! wraps in Tauri commands. All mail content passes through the security pipeline
//! (`tabellarius-mail-security`) before the UI sees it; the UI never gets HTML.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tabellarius_mail_security::{
    BodyInline, BodyParagraph, InspectLimits, Inspection, SecurityAssessment, apply_trusted_sender,
};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use crate::accounts::{ACCOUNT_COLORS, import_legacy_file};
use crate::at_rest::KeyProtector;
use crate::broker::{AccountBroker, BrokerAccount, BrokerAccountKind, BrokerToken, is_user_cancel};
use crate::cache::{Cache, CacheStart, CachedMessage, FolderState, HeaderRow};
use crate::calendar::{self, EventDraftInput, EventMoveInput};
use crate::credentials::{SecretStore, password_key, refresh_token_key};
use crate::error::{MailError, MailResult, codes};
use crate::graph::{FIRST_SYNC_DAYS, GraphClient, OutgoingGraphMessage};
use crate::imap::{ImapClient, MAX_HEADERS_INBOX, MAX_HEADERS_OTHER};
use crate::model::*;
use crate::oauth::{self, Loopback, OAuthConfig};
use crate::outgoing::{self, OutgoingBody, OutgoingPart, Thread};
use crate::trust::normalize_address;
use crate::watch::{self, ChangeFeed, ChangeSource, SyncTick, WatchTiming};
use crate::{presets, smtp};

/// Inbox messages scanned per sync (bodies fetched with BODY.PEEK / $value and run through the
/// detector before anything is opened). Older messages are scanned when opened.
/// A full (user or startup) sync does not wait for the scan: it wakes the background sync,
/// which scans and, while it makes progress, runs again until the inbox is scanned.
pub const SCAN_PER_SYNC: usize = 40;
/// Microsoft messages downloaded at once for the scan (Graph allows 4 concurrent requests per
/// mailbox).
const GRAPH_SCAN_CONCURRENCY: usize = 4;
/// How often background syncs list an account's folders again and ask the server for the
/// custom folders' message counts (a full sync always lists them; counts stay throttled).
pub const FOLDER_REFRESH_EVERY: Duration = Duration::from_secs(15 * 60);
/// Custom folders asked for counts (IMAP STATUS) per round, taken in turn, and the time one
/// round may take; the rest waits for the next round.
const STATUS_PER_ROUND: usize = 50;
const STATUS_BUDGET: Duration = Duration::from_secs(20);
/// Delta pages per role folder and sync (100 messages each); bigger first syncs resume later.
const ROLE_DELTA_PAGES: usize = 50;
/// First sync of a custom folder: the newest IMAP headers kept, the Graph window in days and
/// the Graph pages per sync (the rest resumes on the next open).
pub const CUSTOM_FIRST_HEADERS: usize = 500;
pub const CUSTOM_FIRST_DAYS: i64 = 90;
const CUSTOM_DELTA_PAGES: usize = 10;

/// What one Graph delta round did.
#[derive(Debug, Default)]
struct DeltaRound {
    first_sync: bool,
    added: usize,
    fetched: u64,
}

/// Notifications to the UI (Tauri events in the app, a recorder in tests).
pub trait EngineEvents: Send + Sync {
    fn sync_progress(&self, progress: &[AccountSyncProgress]);
    fn mail_changed(&self);
    fn calendar_changed(&self) {}
    /// Windows could not sign in the account; the sign-in continues in the browser.
    fn sign_in_fallback(&self) {}
    /// New mail arrived in an account's inbox during a background sync (see
    /// [`ArrivalMark`]): never a first sync, a backfill or mail already read.
    fn new_mail(&self, _arrivals: &[NewMessage]) {}
}

/// A Microsoft message (no UIDs) counts as an arrival only if received at most this long
/// before the newest message the inbox already had (servers deliver slightly out of order; a
/// first sync resumed over several rounds brings older mail).
pub const ARRIVAL_SLACK_SECS: i64 = 10 * 60;

/// An account's inbox as it was before a background sync, to tell new arrivals from backfill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalMark {
    pub inbox: FolderId,
    /// Highest message row id in the store before the sync.
    pub max_id: i64,
    /// Highest IMAP UID the inbox had (IMAP accounts).
    pub newest_uid: Option<u32>,
    pub uid_validity: Option<u32>,
    /// Newest date the inbox had (Unix seconds).
    pub newest_date: Option<i64>,
}

/// Whether a message stored by the sync after `mark` is a new arrival worth announcing:
/// inserted since, in that inbox, unread, a server message, and newer than what the inbox had
/// (an IMAP UID above the highest known; else a received time within [`ARRIVAL_SLACK_SECS`] of
/// the newest known).
pub fn is_arrival(mark: &ArrivalMark, m: &CachedMessage) -> bool {
    m.id > mark.max_id
        && m.folder == mark.inbox
        && m.unread
        && !m.local_only
        && match m.uid {
            Some(uid) => mark.newest_uid.is_none_or(|known| uid > known),
            None => mark
                .newest_date
                .is_none_or(|newest| m.date >= newest - ARRIVAL_SLACK_SECS),
        }
}

/// What the stored inspection says, for a notification (trusted senders applied).
fn screening(security: Option<&SecurityAssessment>, inspected: bool) -> Screening {
    use tabellarius_mail_security::Verdict;
    if !inspected {
        return Screening::Unchecked;
    }
    match security.map(|s| s.verdict) {
        None | Some(Verdict::Informational) => Screening::Clean,
        Some(Verdict::Caution) => Screening::Caution,
        Some(Verdict::Suspicious) => Screening::Suspicious,
    }
}

/// Opens a URL in the system browser (never an embedded webview).
pub type BrowserOpener = Arc<dyn Fn(&str) -> MailResult<()> + Send + Sync>;

pub struct EngineConfig {
    pub data_dir: PathBuf,
    pub graph_base: String,
    pub oauth: Option<OAuthConfig>,
    pub open_browser: BrowserOpener,
    /// The system account broker (Windows Web Account Manager), when this platform has one.
    pub broker: Option<Arc<dyn AccountBroker>>,
    /// Wraps the local store's encryption key (Windows DPAPI in the desktop app; see
    /// `at_rest.rs`).
    pub key_protector: Arc<dyn KeyProtector>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesDto {
    pub microsoft_available: bool,
    /// Microsoft accounts connected to Windows can be used (broker present and a client id).
    pub windows_accounts_available: bool,
    pub presets: Vec<presets::PresetDto>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    pub added: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarData {
    pub calendars: Vec<Value>,
    pub events: Vec<Value>,
}

pub struct Engine {
    cache: Cache,
    secrets: Arc<dyn SecretStore>,
    accounts: RwLock<Vec<AccountConfig>>,
    http: reqwest::Client,
    graph: GraphClient,
    oauth: Option<OAuthConfig>,
    open_browser: BrowserOpener,
    broker: Option<Arc<dyn AccountBroker>>,
    events: Arc<dyn EngineEvents>,
    imap: Mutex<HashMap<String, Arc<ImapClient>>>,
    tokens: Mutex<HashMap<String, (Zeroizing<String>, Instant)>>,
    status: StdMutex<HashMap<String, (AccountStatus, Option<String>)>>,
    /// Held for writing by a full sync of every account; background syncs only read it, so they
    /// run side by side for different accounts and skip while a full sync runs.
    sync_lock: tokio::sync::RwLock<()>,
    /// Full syncs waiting for `sync_lock`: a background sync stops its threat scan early so the
    /// full sync (and the progress the user is watching) does not wait for it.
    full_sync_waiting: std::sync::atomic::AtomicUsize,
    sign_in_cancel: StdMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    /// Each account's background work (see [`Watcher`]).
    watchers: StdMutex<HashMap<String, Watcher>>,
    /// Engine-wide background work (the resume detector).
    background: StdMutex<Vec<tokio::task::JoinHandle<()>>>,
    /// False after `shutdown` until `start_watchers`: no watcher starts meanwhile (an account
    /// added or signed in by a command that finishes after the update handoff paused the
    /// engine waits for `start_watchers`). Read and written under the `watchers` lock.
    background_on: std::sync::atomic::AtomicBool,
    watch_timing: StdMutex<WatchTiming>,
    /// When each account's last sync started (background or full).
    last_synced: StdMutex<HashMap<String, tokio::time::Instant>>,
    /// When each account's folder list was last refreshed (in memory: once per app run at most
    /// every `FOLDER_REFRESH_EVERY` without a full sync).
    folders_listed: StdMutex<HashMap<String, Instant>>,
    /// When each account's custom folder counts were last asked for.
    counts_fetched: StdMutex<HashMap<String, Instant>>,
    /// IMAP accounts whose server did not say which folders are subscribed (every folder then
    /// counts as subscribed, so their counts are not asked for in bulk).
    subscriptions_unknown: StdMutex<HashSet<String>>,
    /// Where each account's next round of STATUS commands starts.
    status_cursor: StdMutex<HashMap<String, usize>>,
    /// Custom folders being synced now (see [`SyncingFolder`]).
    syncing: StdMutex<HashSet<FolderId>>,
    /// One lock per account: its full or background sync and the sync of one of its custom
    /// folders never run at the same time (a folder list refresh may delete that folder).
    account_locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// One account's background work: the sync loop and, for IMAP, the IDLE listener. Dropping it
/// (the account was removed, or its watcher replaced) stops both.
struct Watcher {
    tasks: Vec<tokio::task::JoinHandle<()>>,
    /// Asks the sync loop for a sync now.
    wake: Arc<tokio::sync::Notify>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// IDLE connections for one IMAP account, opened through the engine (its stored password).
struct ImapChanges {
    engine: std::sync::Weak<Engine>,
    id: String,
}

#[async_trait::async_trait]
impl ChangeSource for ImapChanges {
    async fn open(&self) -> MailResult<Option<Box<dyn ChangeFeed>>> {
        let Some(engine) = self.engine.upgrade() else {
            return Ok(None);
        };
        let Ok(account) = engine.account(&self.id) else {
            return Ok(None);
        };
        if engine.needs_sign_in(&self.id) {
            // No sign-in attempts until the user acts (the watcher restarts then).
            return Ok(None);
        }
        let client = engine.imap_client(&account).await?;
        drop(engine);
        Ok(client
            .idle_inbox()
            .await?
            .map(|feed| Box::new(feed) as Box<dyn ChangeFeed>))
    }
}

/// Where `Engine::move_messages` files messages: each account's own role folder, or one
/// account's custom folder.
enum MoveTarget {
    Role(FolderRole),
    Custom(Folder),
}

impl Folder {
    /// The folder's id and server id (path or Graph id), for actions on the server.
    fn on_server(&self) -> MailResult<(FolderId, String)> {
        self.remote_id
            .clone()
            .map(|remote| (self.id, remote))
            .ok_or_else(|| MailError::invalid("This folder is not on the server."))
    }
}

/// A custom folder's place in `Engine::syncing` while its sync runs. Dropping it (the sync
/// finished, failed, panicked or its future was dropped) frees the folder for the next sync.
struct SyncingFolder<'a> {
    set: &'a StdMutex<HashSet<FolderId>>,
    id: FolderId,
}

impl<'a> SyncingFolder<'a> {
    /// `None` when the folder is already syncing.
    fn enter(set: &'a StdMutex<HashSet<FolderId>>, id: FolderId) -> Option<Self> {
        let inserted = set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id);
        // Built only once the lock is released: a guard dropped while it is held would deadlock.
        inserted.then(|| Self { set, id })
    }
}

impl Drop for SyncingFolder<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// True when `account` has no entry younger than `FOLDER_REFRESH_EVERY`.
fn due(map: &StdMutex<HashMap<String, Instant>>, account: &str) -> bool {
    map.lock()
        .expect("refresh lock")
        .get(account)
        .is_none_or(|at| at.elapsed() >= FOLDER_REFRESH_EVERY)
}

fn mark_done(map: &StdMutex<HashMap<String, Instant>>, account: &str) {
    map.lock()
        .expect("refresh lock")
        .insert(account.to_string(), Instant::now());
}

/// Longest one message's check may take during a sync scan; past it the message is stored as
/// unchecked and the scan moves on (the stuck check keeps its blocking thread until it ends).
const INSPECTION_TIMEOUT: Duration = Duration::from_secs(30);

/// A scanned message slower than this (fetch and check) gets a diagnostic line.
const SLOW_SCAN: Duration = Duration::from_secs(5);

/// Why the inspector produced no result for a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InspectionFault {
    Panicked,
    TimedOut,
}

impl InspectionFault {
    fn code(self) -> &'static str {
        match self {
            InspectionFault::Panicked => "inspection panicked",
            InspectionFault::TimedOut => "inspection timed out",
        }
    }
}

/// Runs one check, turning a panic into `None`: the inspector is meant never to fail, and a bug
/// in it must cost one message's verdict, not the caller.
fn catch_inspection(check: impl FnOnce() -> Inspection) -> Option<Inspection> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).ok()
}

/// Runs one check on a blocking thread, bounded by `limit`. A check past the limit is abandoned
/// (its thread runs on until it ends).
async fn inspect_bounded(
    check: impl FnOnce() -> Inspection + Send + 'static,
    limit: Duration,
) -> Result<Inspection, InspectionFault> {
    let task = tokio::task::spawn_blocking(move || catch_inspection(check));
    match tokio::time::timeout(limit, task).await {
        Ok(Ok(Some(inspection))) => Ok(inspection),
        Ok(Ok(None) | Err(_)) => Err(InspectionFault::Panicked),
        Err(_) => Err(InspectionFault::TimedOut),
    }
}

/// Counts a full sync waiting for the sync lock while it lives (also when the wait is dropped).
struct WaitingForFullSync<'a>(&'a std::sync::atomic::AtomicUsize);

impl<'a> WaitingForFullSync<'a> {
    fn new(count: &'a std::sync::atomic::AtomicUsize) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        WaitingForFullSync(count)
    }
}

impl Drop for WaitingForFullSync<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Diagnostic lines of a sync's threat scan: counts, sizes, timings and codes only (the message
/// is named by its position in the scan, never by anything from the message).
struct ScanLog {
    kind: &'static str,
    started: Instant,
    scanned: usize,
    failed: usize,
}

impl ScanLog {
    fn start(kind: &'static str, pending: usize) -> ScanLog {
        if pending > 0 {
            tracing::info!(kind, pending, "threat scan started");
        }
        ScanLog {
            kind,
            started: Instant::now(),
            scanned: 0,
            failed: 0,
        }
    }

    fn scanned(
        &mut self,
        index: usize,
        started: Instant,
        fetch: Duration,
        size_bytes: usize,
        fault: Option<InspectionFault>,
    ) {
        self.scanned += 1;
        let elapsed = started.elapsed();
        match fault {
            Some(fault) => {
                self.failed += 1;
                tracing::info!(
                    kind = self.kind,
                    index,
                    size_bytes,
                    elapsed_ms = elapsed.as_millis() as u64,
                    "threat scan: message not checked ({})",
                    fault.code()
                );
            }
            None if elapsed > SLOW_SCAN => tracing::info!(
                kind = self.kind,
                index,
                size_bytes,
                fetch_ms = fetch.as_millis() as u64,
                elapsed_ms = elapsed.as_millis() as u64,
                "threat scan: slow message"
            ),
            None => {}
        }
    }

    fn fetch_failed(&mut self, index: usize, started: Instant, code: &'static str) {
        self.failed += 1;
        tracing::info!(
            kind = self.kind,
            index,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "threat scan: message not fetched: {code}"
        );
    }

    fn yielded(&self, index: usize) {
        tracing::info!(
            kind = self.kind,
            index,
            "threat scan: stopped for a full sync"
        );
    }

    fn end(self) {
        if self.scanned + self.failed > 0 {
            tracing::info!(
                kind = self.kind,
                scanned = self.scanned,
                failed = self.failed,
                elapsed_ms = self.started.elapsed().as_millis() as u64,
                "threat scan finished"
            );
        }
    }
}

/// Diagnostic line of one folder refresh: counts and codes only, never folder names.
fn log_folder_refresh(report: &ReconcileReport, truncated: bool, started: Instant) {
    tracing::info!(
        listed = report.listed,
        newly_missing = report.newly_missing,
        deleted = report.deleted,
        deletion_skipped = report.deletion_skipped,
        truncated,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "folder list refreshed"
    );
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn parse_id(id: &str) -> MailResult<i64> {
    id.parse().map_err(|_| MailError::not_found("The message"))
}

fn text_body(text: &str) -> Vec<BodyParagraph> {
    text.trim()
        .split("\n\n")
        .filter(|block| !block.trim().is_empty())
        .map(|block| BodyParagraph {
            inlines: block
                .lines()
                .enumerate()
                .flat_map(|(i, line)| {
                    let text = BodyInline::Text {
                        text: line.to_string(),
                    };
                    if i == 0 {
                        vec![text]
                    } else {
                        vec![BodyInline::LineBreak, text]
                    }
                })
                .collect(),
        })
        .collect()
}

fn staged_dto(file: crate::cache::StagedFile) -> StagedAttachmentDto {
    StagedAttachmentDto {
        id: file.id.to_string(),
        name: file.name,
        size: file.size,
        content_type: file.content_type,
    }
}

fn single_line(text: &str, max: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

impl Engine {
    pub fn new(
        config: EngineConfig,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn EngineEvents>,
    ) -> MailResult<Arc<Self>> {
        let started = Instant::now();
        let (cache, start) = Cache::open(&config.data_dir, config.key_protector.as_ref())?;
        let store_ms = started.elapsed().as_millis() as u64;
        if let CacheStart::Rebuilt(reason) = start {
            // The empty store has no folder state: the first sync downloads everything again.
            tracing::info!("local mail store rebuilt ({reason:?}); a full sync follows");
        }
        import_legacy_file(&config.data_dir, &cache)?;
        // Files attached in a composer that was never saved as a draft.
        if let Err(e) = cache.purge_staged(now_secs() - 24 * 60 * 60) {
            tracing::info!("could not purge staged attachments: {}", e.message);
        }
        // Messages the inspector failed on are requeued by `recheck_failed_inspections`, after
        // opening and once per build (a full scan of the table; never on the way to the UI).
        let accounts = cache.load_accounts()?;
        tracing::info!(
            store_ms,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "startup: mail store opened"
        );
        let http = reqwest::Client::builder()
            .user_agent(concat!("tabellarius/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .build()
            .map_err(MailError::http_connect)?;
        Ok(Arc::new(Self {
            cache,
            secrets,
            accounts: RwLock::new(accounts),
            graph: GraphClient::new(http.clone(), config.graph_base),
            http,
            oauth: config.oauth,
            open_browser: config.open_browser,
            broker: config.broker,
            events,
            imap: Mutex::new(HashMap::new()),
            tokens: Mutex::new(HashMap::new()),
            status: StdMutex::new(HashMap::new()),
            sync_lock: tokio::sync::RwLock::new(()),
            full_sync_waiting: std::sync::atomic::AtomicUsize::new(0),
            sign_in_cancel: StdMutex::new(None),
            watchers: StdMutex::new(HashMap::new()),
            background_on: std::sync::atomic::AtomicBool::new(true),
            background: StdMutex::new(Vec::new()),
            watch_timing: StdMutex::new(WatchTiming::default()),
            last_synced: StdMutex::new(HashMap::new()),
            folders_listed: StdMutex::new(HashMap::new()),
            counts_fetched: StdMutex::new(HashMap::new()),
            subscriptions_unknown: StdMutex::new(HashSet::new()),
            status_cursor: StdMutex::new(HashMap::new()),
            syncing: StdMutex::new(HashSet::new()),
            account_locks: StdMutex::new(HashMap::new()),
        }))
    }

    /// Messages the inspector failed on are checked again by the next scan, once per `build`
    /// (the app version: only a new build can have fixed the fault). Walks the message table in
    /// small ranges the first time a build runs (the app calls it in the background after
    /// opening) and stops if the engine shuts down.
    pub fn recheck_failed_inspections(&self, build: &str) {
        let started = Instant::now();
        // Stops between ranges once the engine shuts down (exit, update handoff).
        let running = || self.background_on.load(std::sync::atomic::Ordering::SeqCst);
        match self.cache.forget_failed_inspections_once(build, running) {
            Ok(None) => {}
            Ok(Some(count)) => tracing::info!(
                count,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "failed inspections queued to be checked again"
            ),
            Err(e) => tracing::info!("could not requeue failed inspections: {}", e.code),
        }
    }

    pub fn capabilities(&self) -> CapabilitiesDto {
        CapabilitiesDto {
            microsoft_available: self.oauth.is_some(),
            windows_accounts_available: self.windows_broker().is_ok(),
            presets: presets::dtos(),
        }
    }

    // ---- accounts --------------------------------------------------------------------------

    fn account(&self, id: &str) -> MailResult<AccountConfig> {
        self.accounts
            .read()
            .expect("accounts lock")
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| MailError::not_found("The account"))
    }

    fn all_accounts(&self) -> Vec<AccountConfig> {
        self.accounts.read().expect("accounts lock").clone()
    }

    fn persist(&self, accounts: Vec<AccountConfig>) -> MailResult<()> {
        self.cache.save_accounts(&accounts)?;
        *self.accounts.write().expect("accounts lock") = accounts;
        Ok(())
    }

    fn set_status(&self, id: &str, status: AccountStatus, message: Option<String>) {
        self.status
            .lock()
            .expect("status lock")
            .insert(id.to_string(), (status, message));
    }

    fn dto(&self, a: &AccountConfig) -> AccountDto {
        let (status, status_message) = self
            .status
            .lock()
            .expect("status lock")
            .get(&a.id)
            .cloned()
            .unwrap_or((AccountStatus::Connected, None));
        AccountDto {
            id: a.id.clone(),
            label: a.label.clone(),
            email: a.email.clone(),
            kind: a.kind_label(),
            color: a.color.clone(),
            provider: match a.kind {
                AccountKind::Imap(_) => "imap",
                AccountKind::Microsoft { .. } => "microsoft",
            },
            can_modify: a.can_modify(),
            can_send: a.can_send(),
            status,
            status_message,
        }
    }

    pub fn accounts(&self) -> Vec<AccountDto> {
        self.all_accounts().iter().map(|a| self.dto(a)).collect()
    }

    fn next_color(&self) -> String {
        let used = self.all_accounts().len();
        ACCOUNT_COLORS[used % ACCOUNT_COLORS.len()].to_string()
    }

    fn default_label(email: &str) -> String {
        email
            .rsplit_once('@')
            .and_then(|(_, d)| d.split('.').next())
            .map(|d| {
                let mut c = d.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            })
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| "Mail".to_string())
    }

    /// Adds an IMAP/SMTP account after a successful login. The password goes only to the
    /// credential store.
    pub async fn add_imap_account(
        self: &Arc<Self>,
        input: ImapAccountInput,
    ) -> MailResult<AccountDto> {
        let email = input.email.trim().to_string();
        if !looks_like_email(&email) {
            return Err(MailError::invalid("Enter a valid email address."));
        }
        if input.password.is_empty() {
            return Err(MailError::invalid("Enter the password (or app password)."));
        }
        input.imap.validate("IMAP")?;
        if let Some(smtp) = &input.smtp {
            smtp.validate("SMTP")?;
        }
        let username = Some(input.username.trim())
            .filter(|u| !u.is_empty())
            .unwrap_or(&email)
            .to_string();
        if self
            .all_accounts()
            .iter()
            .any(|a| a.email.eq_ignore_ascii_case(&email) && matches!(a.kind, AccountKind::Imap(_)))
        {
            return Err(MailError::new(
                codes::DUPLICATE_ACCOUNT,
                "This account is already added.",
            ));
        }
        let preset = input
            .preset_id
            .as_deref()
            .and_then(presets::by_id)
            .or_else(|| presets::for_email(&email));
        let settings = ImapAccountSettings {
            imap: ServerSettings {
                host: input.imap.host.trim().to_string(),
                ..input.imap.clone()
            },
            smtp: input.smtp.clone().map(|s| ServerSettings {
                host: s.host.trim().to_string(),
                ..s
            }),
            username,
            save_sent_copy: preset.map(|p| !p.server_saves_sent).unwrap_or(true),
            preset_id: preset.map(|p| p.id.to_string()),
        };
        let client = Arc::new(ImapClient::new(settings.clone(), input.password.clone()));
        client.test_login().await?;
        let account = AccountConfig {
            id: uuid::Uuid::new_v4().to_string(),
            label: Some(input.label.trim())
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| Self::default_label(&email)),
            display_name: crate::headers::clean(&input.display_name, 200),
            email,
            color: self.next_color(),
            kind: AccountKind::Imap(settings),
        };
        self.secrets
            .set(&password_key(&account.id), &input.password)?;
        let mut accounts = self.all_accounts();
        accounts.push(account.clone());
        if let Err(e) = self.persist(accounts) {
            let _ = self.secrets.delete(&password_key(&account.id));
            return Err(e);
        }
        self.imap.lock().await.insert(account.id.clone(), client);
        self.set_status(&account.id, AccountStatus::Connected, None);
        self.start_watcher(&account);
        Ok(self.dto(&account))
    }

    /// Microsoft sign-in in the system browser (PKCE, loopback). Signing in to an account that
    /// is already added refreshes its token and permissions.
    /// `login_hint`: the address to start the sign-in page at (optional).
    pub async fn add_microsoft_account(
        self: &Arc<Self>,
        login_hint: Option<&str>,
    ) -> MailResult<AccountDto> {
        let config = self.oauth.clone().ok_or_else(|| {
            MailError::new(
                codes::SIGN_IN_UNAVAILABLE,
                "Microsoft accounts are not available in this build.",
            )
        })?;
        let loopback = Loopback::bind().await?;
        let (verifier, challenge) = oauth::pkce();
        let state = oauth::new_state();
        let redirect = loopback.redirect_uri();
        (self.open_browser)(&config.authorize_url(&redirect, &state, &challenge, login_hint))?;
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        *self.sign_in_cancel.lock().expect("cancel lock") = Some(cancel_tx);
        let code = tokio::select! {
            code = loopback.wait_for_code(&state, oauth::SIGN_IN_TIMEOUT) => code?,
            _ = cancel_rx => return Err(MailError::new(codes::SIGN_IN_CANCELLED, "Sign-in was cancelled.")),
        };
        drop(loopback);
        let tokens = oauth::exchange_code(&self.http, &config, &code, &verifier, &redirect).await?;
        let refresh = tokens.refresh_token.clone().ok_or_else(|| {
            MailError::new(
                codes::SIGN_IN_FAILED,
                "Microsoft did not allow offline access for this account.",
            )
        })?;
        self.finish_microsoft_sign_in(MicrosoftSignIn {
            access_token: tokens.access_token.clone(),
            expires_in: tokens.expires_in,
            granted_scopes: tokens.granted_scopes(),
            credential: MicrosoftCredential::RefreshToken(refresh),
        })
        .await
    }

    /// The broker and the Microsoft configuration, or why accounts connected to Windows
    /// cannot be used.
    fn windows_broker(&self) -> MailResult<(Arc<dyn AccountBroker>, OAuthConfig)> {
        match (&self.broker, &self.oauth) {
            (Some(broker), Some(config)) => Ok((broker.clone(), config.clone())),
            _ => Err(MailError::new(
                codes::SIGN_IN_UNAVAILABLE,
                "Accounts connected to Windows are not available in this build.",
            )),
        }
    }

    /// Microsoft accounts connected to Windows that can be added (empty when unavailable).
    pub async fn windows_accounts(&self) -> Vec<BrokerAccount> {
        let Ok((broker, _)) = self.windows_broker() else {
            return Vec::new();
        };
        match broker.accounts().await {
            Ok(accounts) => accounts,
            Err(e) => {
                tracing::info!("system accounts unavailable: {}", e.code);
                Vec::new()
            }
        }
    }

    /// Adds (or signs in again) a Microsoft account connected to Windows. `Some(id)`: that
    /// account, silently when Windows can, else with the Windows dialog; `None`: the Windows
    /// dialog for a personal account. Only for user actions (it may show UI). Nothing is
    /// written to the credential store: Windows keeps the credentials.
    ///
    /// When Windows fails for any reason but the user's cancel, the sign-in continues in the
    /// browser (`sign_in_fallback` event, `login_hint` = the address when known). A personal
    /// account goes to the browser as soon as the silent request fails, without the Windows
    /// dialog (which fails for some personal accounts, e.g. error 0x80048820).
    pub async fn add_windows_account(
        self: &Arc<Self>,
        account_id: Option<&str>,
    ) -> MailResult<AccountDto> {
        let (broker, config) = self.windows_broker()?;
        let account_id = account_id.map(str::trim);
        if account_id == Some("") {
            return Err(MailError::invalid("Unknown Windows account."));
        }
        let (personal, hint) = match account_id {
            None => (true, None),
            Some(id) => self.windows_account_facts(&broker, id).await,
        };
        let (broker_id, token) =
            match Self::windows_token(&broker, &config.scopes, account_id, personal).await {
                Ok(signed_in) => signed_in,
                Err(e) if is_user_cancel(&e) => return Err(e),
                Err(e) => {
                    tracing::info!(
                        "Windows sign-in failed ({}, {} account); continuing in the browser",
                        e.code,
                        if personal {
                            "personal"
                        } else {
                            "work or school"
                        }
                    );
                    self.events.sign_in_fallback();
                    return self.add_microsoft_account(hint.as_deref()).await;
                }
            };
        let granted_scopes = if token.granted_scopes.is_empty() {
            requested_scopes(&config.scopes)
        } else {
            token.granted_scopes
        };
        self.finish_microsoft_sign_in(MicrosoftSignIn {
            access_token: token.access_token,
            expires_in: token.expires_in,
            granted_scopes,
            credential: MicrosoftCredential::Broker(broker_id),
        })
        .await
    }

    /// Whether a Windows account is personal, and its address when known. Windows lists only
    /// work or school accounts to apps, so an account it does not list is taken as personal.
    async fn windows_account_facts(
        &self,
        broker: &Arc<dyn AccountBroker>,
        id: &str,
    ) -> (bool, Option<String>) {
        let listed = broker
            .accounts()
            .await
            .unwrap_or_default()
            .into_iter()
            .find(|a| a.id == id);
        let known = self.all_accounts().into_iter().find(|a| {
            matches!(&a.kind, AccountKind::Microsoft { broker_account_id: Some(b), .. } if b == id)
        });
        let personal = listed
            .as_ref()
            .is_none_or(|a| a.kind == BrokerAccountKind::Personal);
        let email = listed
            .map(|a| a.email)
            .or(known.map(|a| a.email))
            .filter(|e| looks_like_email(e));
        (personal, email)
    }

    /// The broker's token: silent first for a known account; the Windows dialog after a silent
    /// failure only for work or school accounts, or directly for the personal-account picker.
    async fn windows_token(
        broker: &Arc<dyn AccountBroker>,
        scopes: &str,
        account_id: Option<&str>,
        personal: bool,
    ) -> MailResult<(String, BrokerToken)> {
        match account_id {
            Some(id) => match broker.token_silent(id, scopes).await {
                Ok(token) => Ok((id.to_string(), token)),
                Err(e) if personal || is_user_cancel(&e) => Err(e),
                Err(_) => {
                    let (account, token) = broker.token_interactive(Some(id), scopes).await?;
                    Ok((account.id, token))
                }
            },
            None => {
                let (account, token) = broker.token_interactive(None, scopes).await?;
                Ok((account.id, token))
            }
        }
    }

    /// Adds the signed-in Microsoft account, or updates the one with the same address (new
    /// permissions; switching between browser and Windows sign-in drops the old credential).
    async fn finish_microsoft_sign_in(
        self: &Arc<Self>,
        sign_in: MicrosoftSignIn,
    ) -> MailResult<AccountDto> {
        let me = self.graph.me(&sign_in.access_token).await?;
        let email = me
            .mail
            .clone()
            .or(me.user_principal_name.clone())
            .map(|e| crate::headers::clean(&e, 254))
            .unwrap_or_default();
        if email.is_empty() {
            return Err(MailError::new(
                codes::SIGN_IN_FAILED,
                "The Microsoft account has no mailbox address.",
            ));
        }
        let broker_account_id = match &sign_in.credential {
            MicrosoftCredential::Broker(id) => Some(id.clone()),
            MicrosoftCredential::RefreshToken(_) => None,
        };
        let kind = AccountKind::Microsoft {
            granted_scopes: sign_in.granted_scopes,
            broker_account_id,
        };
        let mut accounts = self.all_accounts();
        let existing = accounts.iter().position(|a| {
            a.email.eq_ignore_ascii_case(&email) && matches!(a.kind, AccountKind::Microsoft { .. })
        });
        let account = match existing {
            Some(i) => {
                accounts[i].kind = kind;
                accounts[i].clone()
            }
            None => {
                let a = AccountConfig {
                    id: uuid::Uuid::new_v4().to_string(),
                    label: Self::default_label(&email),
                    display_name: crate::headers::clean(
                        me.display_name.as_deref().unwrap_or(""),
                        200,
                    ),
                    email,
                    color: self.next_color(),
                    kind,
                };
                accounts.push(a.clone());
                a
            }
        };
        match &sign_in.credential {
            MicrosoftCredential::RefreshToken(refresh) => {
                self.secrets.set(&refresh_token_key(&account.id), refresh)?
            }
            MicrosoftCredential::Broker(_) => {
                self.secrets.delete(&refresh_token_key(&account.id))?
            }
        }
        self.persist(accounts)?;
        let expires = Instant::now() + Duration::from_secs(sign_in.expires_in.unwrap_or(3600));
        self.tokens
            .lock()
            .await
            .insert(account.id.clone(), (sign_in.access_token, expires));
        self.set_status(&account.id, AccountStatus::Connected, None);
        // A new account starts watching; one signed in again restarts (no backoff left over
        // from the failures) and syncs now.
        self.start_watcher(&account);
        if existing.is_some() {
            self.wake(&account.id);
        }
        Ok(self.dto(&account))
    }

    pub fn cancel_sign_in(&self) {
        if let Some(tx) = self.sign_in_cancel.lock().expect("cancel lock").take() {
            let _ = tx.send(());
        }
    }

    /// Removes the account, its secrets and its cached mail from this PC (nothing on the server).
    pub async fn remove_account(&self, id: &str) -> MailResult<()> {
        let account = self.account(id)?;
        drop(self.watchers.lock().expect("watchers lock").remove(id));
        self.secrets.delete(&password_key(&account.id))?;
        self.secrets.delete(&refresh_token_key(&account.id))?;
        self.cache.delete_account(id)?;
        let accounts = self
            .all_accounts()
            .into_iter()
            .filter(|a| a.id != id)
            .collect();
        self.persist(accounts)?;
        self.imap.lock().await.remove(id);
        self.tokens.lock().await.remove(id);
        self.status.lock().expect("status lock").remove(id);
        self.last_synced.lock().expect("sync times").remove(id);
        self.events.mail_changed();
        self.events.calendar_changed();
        Ok(())
    }

    async fn imap_client(&self, account: &AccountConfig) -> MailResult<Arc<ImapClient>> {
        let AccountKind::Imap(settings) = &account.kind else {
            return Err(MailError::invalid("Not an IMAP account."));
        };
        let mut clients = self.imap.lock().await;
        if let Some(c) = clients.get(&account.id) {
            return Ok(c.clone());
        }
        let password = self
            .secrets
            .get(&password_key(&account.id))?
            .ok_or_else(|| {
                MailError::new(
                    codes::SIGN_IN_REQUIRED,
                    "The password of this account is missing; remove and add it again.",
                )
            })?;
        let client = Arc::new(ImapClient::new(settings.clone(), password));
        clients.insert(account.id.clone(), client.clone());
        Ok(client)
    }

    /// A valid Graph access token (refreshed with the stored refresh token when needed).
    async fn access_token(&self, account: &AccountConfig) -> MailResult<Zeroizing<String>> {
        if let Some((token, expires)) = self.tokens.lock().await.get(&account.id)
            && *expires > Instant::now() + Duration::from_secs(120)
        {
            return Ok(token.clone());
        }
        if let AccountKind::Microsoft {
            broker_account_id: Some(broker_id),
            ..
        } = &account.kind
        {
            return self.broker_access_token(account, broker_id).await;
        }
        let config = self.oauth.clone().ok_or_else(|| {
            MailError::new(
                codes::SIGN_IN_UNAVAILABLE,
                "Microsoft accounts are not available in this build.",
            )
        })?;
        let refresh = self
            .secrets
            .get(&refresh_token_key(&account.id))?
            .ok_or_else(|| {
                MailError::new(
                    codes::SIGN_IN_REQUIRED,
                    "Sign in to this Microsoft account again.",
                )
            })?;
        let tokens = match oauth::refresh(&self.http, &config, &refresh).await {
            Ok(t) => t,
            Err(e) => {
                if e.code == codes::SIGN_IN_REQUIRED {
                    self.set_status(
                        &account.id,
                        AccountStatus::SignInRequired,
                        Some(e.message.clone()),
                    );
                }
                return Err(e);
            }
        };
        if let Some(rotated) = tokens
            .refresh_token
            .as_deref()
            .filter(|r| *r != refresh.as_str())
        {
            self.secrets.set(&refresh_token_key(&account.id), rotated)?;
        }
        self.update_granted_scopes(account, tokens.granted_scopes())?;
        let expires = Instant::now() + Duration::from_secs(tokens.expires_in.unwrap_or(3600));
        self.tokens
            .lock()
            .await
            .insert(account.id.clone(), (tokens.access_token.clone(), expires));
        Ok(tokens.access_token)
    }

    /// A token from the system broker, silently only: background sync never shows UI. When
    /// Windows needs the user, the account is marked "sign in again" and the user signs in from
    /// Add account (a user action, `add_windows_account`).
    async fn broker_access_token(
        &self,
        account: &AccountConfig,
        broker_id: &str,
    ) -> MailResult<Zeroizing<String>> {
        let (broker, config) = self.windows_broker()?;
        let token = match broker.token_silent(broker_id, &config.scopes).await {
            Ok(token) => token,
            Err(e) => {
                tracing::info!("silent Windows sign-in failed: {}", e.code);
                let message = "Sign in to this Microsoft account again.".to_string();
                self.set_status(
                    &account.id,
                    AccountStatus::SignInRequired,
                    Some(message.clone()),
                );
                return Err(MailError::new(codes::SIGN_IN_REQUIRED, message));
            }
        };
        self.update_granted_scopes(account, token.granted_scopes)?;
        let expires = Instant::now() + Duration::from_secs(token.expires_in.unwrap_or(3600));
        self.tokens
            .lock()
            .await
            .insert(account.id.clone(), (token.access_token.clone(), expires));
        Ok(token.access_token)
    }

    /// Keeps the account's capabilities in line with the scopes a new token carries.
    fn update_granted_scopes(
        &self,
        account: &AccountConfig,
        granted: Vec<String>,
    ) -> MailResult<()> {
        let AccountKind::Microsoft { granted_scopes, .. } = &account.kind else {
            return Ok(());
        };
        if granted.is_empty() || *granted_scopes == granted {
            return Ok(());
        }
        let accounts = self
            .all_accounts()
            .into_iter()
            .map(|mut a| {
                if a.id == account.id
                    && let AccountKind::Microsoft { granted_scopes, .. } = &mut a.kind
                {
                    *granted_scopes = granted.clone();
                }
                a
            })
            .collect();
        self.persist(accounts)
    }

    // ---- sync ------------------------------------------------------------------------------

    /// Syncs every account (in parallel), reporting progress; returns new inbox messages.
    pub async fn sync_all(self: &Arc<Self>) -> MailResult<SyncOutcome> {
        let accounts = self.all_accounts();
        let progress = Arc::new(StdMutex::new(
            accounts
                .iter()
                .map(|a| AccountSyncProgress {
                    account_id: a.id.clone(),
                    fraction: 0.0,
                    stage: SyncStage::Connecting,
                    fetched: 0,
                    total: 0,
                })
                .collect::<Vec<_>>(),
        ));
        // Shown at once: a background sync may still hold the lock for a moment.
        self.events
            .sync_progress(&progress.lock().expect("progress").clone());
        let _guard = {
            let _waiting = WaitingForFullSync::new(&self.full_sync_waiting);
            self.sync_lock.write().await
        };
        for account in &accounts {
            self.mark_synced(&account.id);
        }
        let runs = accounts.iter().enumerate().map(|(slot, account)| {
            let progress = progress.clone();
            let engine = self.clone();
            async move {
                let report = |p: AccountSyncProgress| {
                    let mut all = progress.lock().unwrap_or_else(|e| e.into_inner());
                    all[slot] = p;
                    engine.events.sync_progress(&all);
                };
                // A fault anywhere in one account's sync must end that account's progress, not
                // leave the sync (and its progress overlay) stuck.
                let run = std::panic::AssertUnwindSafe(engine.sync_account(account, true, &report));
                match futures::FutureExt::catch_unwind(run).await {
                    Ok(added) => added,
                    Err(_) => {
                        tracing::info!("account sync panicked");
                        report(AccountSyncProgress {
                            account_id: account.id.clone(),
                            fraction: 1.0,
                            stage: SyncStage::Done,
                            fetched: 0,
                            total: 0,
                        });
                        0
                    }
                }
            }
        });
        let waiting: Vec<bool> = accounts.iter().map(|a| self.needs_sign_in(&a.id)).collect();
        let added = futures::future::join_all(runs).await.into_iter().sum();
        // A manual sync that signs in again an account that was waiting for it restarts its
        // background work (stopped meanwhile so as not to lock the account out).
        for (account, waited) in accounts.iter().zip(waiting) {
            if waited && !self.needs_sign_in(&account.id) {
                self.start_watcher(account);
            }
        }
        self.events.mail_changed();
        // The threat scan runs in the background syncs, not in this one.
        drop(_guard);
        for account in &accounts {
            self.wake(&account.id);
        }
        Ok(SyncOutcome { added })
    }

    /// Runs every account's background sync (and so its inbox threat scan) now, waiting for a
    /// watcher's sync in progress. The app leaves this to the watchers; tests call it.
    #[doc(hidden)]
    pub async fn scan_inboxes_now(self: &Arc<Self>) {
        for account in self.all_accounts() {
            while matches!(self.sync_quietly(&account.id).await, SyncTick::Busy) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    /// Background sync of one account (watchers): `Busy` while a full sync or another sync of
    /// the account runs (the watcher tries again soon), `Gone` once the account was removed,
    /// `SignInRequired` while its sign-in is refused (no attempt is made: repeated refused
    /// sign-ins can lock the account; signing in again or a manual sync restarts it). The UI is
    /// told to reload only when the sync changed something it shows.
    async fn sync_quietly(self: &Arc<Self>, id: &str) -> SyncTick {
        let Ok(account) = self.account(id) else {
            return SyncTick::Gone;
        };
        if self.needs_sign_in(id) {
            return SyncTick::SignInRequired;
        }
        let Ok(_all) = self.sync_lock.try_read() else {
            return SyncTick::Busy;
        };
        let lock = self.account_lock(id);
        let Ok(held) = lock.try_lock() else {
            return SyncTick::Busy;
        };
        self.mark_synced(id);
        let mark = self.arrival_mark(id);
        let before = (self.cache.account_fingerprint(id).ok(), self.status_of(id));
        let unscanned_before = self.unscanned_in_inbox(id);
        self.sync_account_locked(&account, false, &|_| {}, held)
            .await;
        // More of the inbox to scan and this round made progress: run again now rather than at
        // the next tick (a round that scanned nothing, e.g. offline, waits for the tick).
        let unscanned_after = self.unscanned_in_inbox(id);
        if unscanned_after > 0 && unscanned_after < unscanned_before {
            self.wake(id);
        }
        let after = (self.cache.account_fingerprint(id).ok(), self.status_of(id));
        if before.0.is_none() || before != after {
            self.events.mail_changed();
        }
        if let Some(mark) = mark {
            let arrivals = self.arrivals(&account, &mark);
            if !arrivals.is_empty() {
                self.events.new_mail(&arrivals);
            }
        }
        if self.needs_sign_in(id) {
            SyncTick::SignInRequired
        } else {
            SyncTick::Ran
        }
    }

    /// The inbox before a background sync; `None` while it was never synced (its first sync
    /// announces nothing).
    fn arrival_mark(&self, account: &str) -> Option<ArrivalMark> {
        let inbox = self.cache.role_folder(account, FolderRole::Inbox).ok()??;
        let state = self.cache.folder_state(inbox.id).ok()??;
        Some(ArrivalMark {
            inbox: inbox.id,
            max_id: self.cache.max_message_id().ok()?,
            newest_uid: self.cache.uids(inbox.id).ok()?.into_iter().max(),
            uid_validity: state.uid_validity,
            newest_date: self.cache.newest_date(inbox.id).ok()?,
        })
    }

    /// The new arrivals since `mark` (none when the inbox was reset, e.g. a new UIDVALIDITY).
    fn arrivals(&self, account: &AccountConfig, mark: &ArrivalMark) -> Vec<NewMessage> {
        let Ok(Some(state)) = self.cache.folder_state(mark.inbox) else {
            return Vec::new();
        };
        if state.uid_validity != mark.uid_validity {
            return Vec::new();
        }
        let Ok(inserted) = self.cache.inserted_since(mark.inbox, mark.max_id) else {
            return Vec::new();
        };
        let trusted = self
            .trusted_set()
            .unwrap_or_else(|_| TrustedSet(HashSet::new()));
        inserted
            .iter()
            .filter(|m| is_arrival(mark, m))
            .map(|m| {
                let dto = Self::to_dto(m, &trusted);
                let inspected = m.inspection.is_some();
                NewMessage {
                    id: dto.id,
                    account_id: m.account_id.clone(),
                    account_label: account.label.clone(),
                    from_name: m.from_name.clone(),
                    from_email: m.from_email.clone(),
                    subject: m.subject.clone(),
                    screening: screening(dto.security.as_ref(), inspected),
                }
            })
            .collect()
    }

    /// The account's status and its message, as the account list shows them.
    fn status_of(&self, id: &str) -> Option<(AccountStatus, Option<String>)> {
        self.status.lock().expect("status lock").get(id).cloned()
    }

    /// The account's sign-in was refused: background work makes no attempt until the user acts.
    fn needs_sign_in(&self, id: &str) -> bool {
        matches!(self.status_of(id), Some((AccountStatus::SignInRequired, _)))
    }

    fn mark_synced(&self, id: &str) {
        self.last_synced
            .lock()
            .expect("sync times")
            .insert(id.to_string(), tokio::time::Instant::now());
    }

    /// Inbox messages not scanned yet, counted up to one more than a scan round takes.
    fn unscanned_in_inbox(&self, account: &str) -> usize {
        let Ok(Some(inbox)) = self.cache.role_folder(account, FolderRole::Inbox) else {
            return 0;
        };
        self.cache
            .unscanned(inbox.id, SCAN_PER_SYNC + 1)
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// A background (not `full`) sync's threat scan stops while a full sync waits for it: the
    /// rest is scanned by that full sync.
    fn scan_yields(&self, full: bool) -> bool {
        !full
            && self
                .full_sync_waiting
                .load(std::sync::atomic::Ordering::SeqCst)
                > 0
    }

    /// The account's sync lock (see `account_locks`).
    fn account_lock(&self, account: &str) -> Arc<Mutex<()>> {
        self.account_locks
            .lock()
            .expect("account locks")
            .entry(account.to_string())
            .or_default()
            .clone()
    }

    /// Syncs the account's role folders (custom folders sync when opened, see `sync_folder`).
    /// `full`: a user or startup sync, which also lists the folders again.
    async fn sync_account(
        &self,
        account: &AccountConfig,
        full: bool,
        report: &(dyn Fn(AccountSyncProgress) + Sync),
    ) -> usize {
        let lock = self.account_lock(&account.id);
        let held = lock.lock().await;
        self.sync_account_locked(account, full, report, held).await
    }

    /// `sync_account` once the account's lock is held (`_held`, released at the end).
    async fn sync_account_locked(
        &self,
        account: &AccountConfig,
        full: bool,
        report: &(dyn Fn(AccountSyncProgress) + Sync),
        _held: tokio::sync::MutexGuard<'_, ()>,
    ) -> usize {
        let id = account.id.clone();
        let p = |fraction: f64, stage: SyncStage, fetched: u64, total: u64| AccountSyncProgress {
            account_id: id.clone(),
            fraction: fraction.clamp(0.0, 1.0),
            stage,
            fetched,
            total,
        };
        report(p(0.02, SyncStage::Connecting, 0, 0));
        let started = Instant::now();
        let kind = match &account.kind {
            AccountKind::Imap(_) => "imap",
            AccountKind::Microsoft { .. } => "microsoft",
        };
        let result = match &account.kind {
            AccountKind::Imap(_) => self.sync_imap(account, full, report, &p).await,
            AccountKind::Microsoft { .. } => self.sync_graph(account, full, report, &p).await,
        };
        if let Err(e) = &result {
            tracing::info!(
                kind,
                full,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "account sync failed: {}",
                e.code
            );
        }
        match result {
            Ok((added, total)) => {
                self.set_status(&account.id, AccountStatus::Connected, None);
                report(p(1.0, SyncStage::Done, total, total));
                added
            }
            Err(e) => {
                let status = if e.code == codes::SIGN_IN_REQUIRED || e.code == codes::AUTH_FAILED {
                    AccountStatus::SignInRequired
                } else {
                    AccountStatus::Error
                };
                self.set_status(&account.id, status, Some(e.message));
                report(p(1.0, SyncStage::Done, 0, 0));
                0
            }
        }
    }

    /// The account's folders as the local store keeps them.
    fn account_folders(&self, account: &str) -> MailResult<Vec<Folder>> {
        Ok(self
            .cache
            .folders()?
            .into_iter()
            .filter(|f| f.account_id == account)
            .collect())
    }

    /// Lists the IMAP account's folders into the store when asked (`force`), when the list is
    /// old, or when the store has no inbox for it yet. A failed listing keeps the stored folders
    /// (and waits `FOLDER_REFRESH_EVERY` before a background sync tries again); it is an error
    /// only while the account has no folders yet.
    async fn refresh_imap_folders(
        &self,
        account: &AccountConfig,
        client: &ImapClient,
        force: bool,
    ) -> MailResult<()> {
        let known = self
            .cache
            .role_folder(&account.id, FolderRole::Inbox)?
            .is_some_and(|f| f.remote_id.is_some());
        if !force && known && !due(&self.folders_listed, &account.id) {
            return Ok(());
        }
        let started = Instant::now();
        let listing = match client.list_folders().await {
            Ok(listing) => listing,
            Err(e) if known => {
                tracing::info!("folder list unavailable: {}", e.code);
                mark_done(&self.folders_listed, &account.id);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        {
            let mut unknown = self.subscriptions_unknown.lock().expect("subscriptions");
            if listing.subscriptions_known {
                unknown.remove(&account.id);
            } else {
                unknown.insert(account.id.clone());
            }
        }
        let report = self
            .cache
            .reconcile_folders(&account.id, &listing, now_secs())?;
        log_folder_refresh(&report, false, started);
        mark_done(&self.folders_listed, &account.id);
        Ok(())
    }

    /// Unread/total counts of the subscribed custom folders (STATUS), at most every
    /// `FOLDER_REFRESH_EVERY`, `STATUS_PER_ROUND` folders in turn within `STATUS_BUDGET`; none
    /// when the server did not say which folders are subscribed (a custom folder still gets its
    /// counts when opened). Failures only leave the old counts.
    async fn refresh_imap_counts(&self, account: &AccountConfig, client: &ImapClient) {
        if !due(&self.counts_fetched, &account.id) {
            return;
        }
        mark_done(&self.counts_fetched, &account.id);
        if self
            .subscriptions_unknown
            .lock()
            .expect("subscriptions")
            .contains(&account.id)
        {
            return;
        }
        let Ok(folders) = self.account_folders(&account.id) else {
            return;
        };
        let custom: Vec<&Folder> = folders
            .iter()
            .filter(|f| f.role.is_none() && f.selectable && f.subscribed && f.remote_id.is_some())
            .collect();
        let names: Vec<String> = {
            let mut cursors = self.status_cursor.lock().expect("status cursor");
            let cursor = cursors.entry(account.id.clone()).or_default();
            let start = if *cursor < custom.len() { *cursor } else { 0 };
            let round: Vec<String> = custom
                .iter()
                .cycle()
                .skip(start)
                .take(custom.len().min(STATUS_PER_ROUND))
                .filter_map(|f| f.remote_id.clone())
                .collect();
            *cursor = start + round.len();
            round
        };
        match client.folder_counts(&names, STATUS_BUDGET).await {
            Ok(counts) => {
                for (name, unread, total) in counts {
                    if let Some(f) = custom
                        .iter()
                        .find(|f| f.remote_id.as_deref() == Some(&name))
                    {
                        let _ = self.cache.set_folder_counts(f.id, unread, total);
                    }
                }
            }
            Err(e) => tracing::info!("folder counts unavailable: {}", e.code),
        }
    }

    async fn sync_imap(
        &self,
        account: &AccountConfig,
        full: bool,
        report: &(dyn Fn(AccountSyncProgress) + Sync),
        p: &(dyn Fn(f64, SyncStage, u64, u64) -> AccountSyncProgress + Sync),
    ) -> MailResult<(usize, u64)> {
        let client = self.imap_client(account).await?;
        self.refresh_imap_folders(account, &client, full).await?;
        let folders = self.account_folders(&account.id)?;
        let roles: Vec<(FolderRole, FolderId, String)> = FolderRole::ALL
            .into_iter()
            .filter_map(|role| {
                folders
                    .iter()
                    .find(|f| f.role == Some(role) && f.selectable)
                    .and_then(|f| f.remote_id.clone().map(|path| (role, f.id, path)))
            })
            .collect();
        let mut added_inbox = 0;
        let mut total = 0u64;
        let span = 0.7 / roles.len().max(1) as f64;
        for (i, (role, folder, name)) in roles.iter().enumerate() {
            let first_sync = self.cache.folder_state(*folder)?.is_none();
            let base = 0.05 + span * i as f64;
            let limit = if *role == FolderRole::Inbox {
                MAX_HEADERS_INBOX
            } else {
                MAX_HEADERS_OTHER
            };
            let outcome = client
                .sync_folder(
                    &self.cache,
                    &account.id,
                    *folder,
                    name,
                    limit,
                    |done, of| {
                        let f = if of == 0 {
                            1.0
                        } else {
                            done as f64 / of as f64
                        };
                        report(p(
                            base + span * f,
                            SyncStage::Headers,
                            done as u64,
                            of as u64,
                        ));
                    },
                )
                .await?;
            total += outcome.total as u64;
            if *role == FolderRole::Inbox && !first_sync {
                added_inbox += outcome.added;
            }
        }
        self.refresh_imap_counts(account, &client).await;
        let Some((_, inbox, inbox_name)) = roles.iter().find(|(r, _, _)| *r == FolderRole::Inbox)
        else {
            return Ok((added_inbox, total));
        };
        let pending = if full {
            Vec::new()
        } else {
            self.cache.unscanned(*inbox, SCAN_PER_SYNC)?
        };
        let mut log = ScanLog::start("imap", pending.len());
        for (i, message) in pending.iter().enumerate() {
            if self.scan_yields(full) {
                log.yielded(i);
                break;
            }
            report(p(
                0.75 + 0.25 * i as f64 / pending.len() as f64,
                SyncStage::Scanning,
                total,
                total,
            ));
            let Some(uid) = message.uid else { continue };
            let started = Instant::now();
            match client.fetch_raw(inbox_name, uid).await {
                Ok(raw) => {
                    let fetch = started.elapsed();
                    let size = raw.len();
                    let fault = self.scan_message(message.id, raw).await?;
                    log.scanned(i, started, fetch, size, fault);
                }
                // The server stopped answering: the rest waits for the next sync.
                Err(e) if e.code == codes::CONNECT_FAILED => {
                    log.fetch_failed(i, started, e.code);
                    break;
                }
                Err(e) => log.fetch_failed(i, started, e.code),
            }
        }
        log.end();
        Ok((added_inbox, total))
    }

    /// Lists the Microsoft account's folders (with their counts) into the store when asked
    /// (`force`), when the list is old, or when the store has no inbox for it yet.
    async fn refresh_graph_folders(
        &self,
        account: &AccountConfig,
        token: &str,
        force: bool,
    ) -> MailResult<()> {
        let known = self
            .cache
            .role_folder(&account.id, FolderRole::Inbox)?
            .is_some_and(|f| f.remote_id.is_some());
        if !force && known && !due(&self.folders_listed, &account.id) {
            return Ok(());
        }
        let started = Instant::now();
        let tree = self.graph.mail_folders(token).await?;
        // Well-known folder ids never change: asked once, then read from the store.
        let mut roles = HashMap::new();
        for role in FolderRole::ALL {
            let stored = self
                .cache
                .role_folder(&account.id, role)?
                .and_then(|f| f.remote_id);
            let id = match stored {
                Some(id) => Some(id),
                None => self.graph.folder_id(token, role).await?,
            };
            if let Some(id) = id {
                roles.insert(role, id);
            }
        }
        let listing = crate::graph::discover(&tree, &roles);
        let report = self
            .cache
            .reconcile_folders(&account.id, &listing, now_secs())?;
        log_folder_refresh(&report, tree.truncated, started);
        mark_done(&self.folders_listed, &account.id);
        mark_done(&self.counts_fetched, &account.id);
        Ok(())
    }

    async fn sync_graph(
        &self,
        account: &AccountConfig,
        full: bool,
        report: &(dyn Fn(AccountSyncProgress) + Sync),
        p: &(dyn Fn(f64, SyncStage, u64, u64) -> AccountSyncProgress + Sync),
    ) -> MailResult<(usize, u64)> {
        let token = self.access_token(account).await?;
        self.refresh_graph_folders(account, &token, full).await?;
        let folders = self.account_folders(&account.id)?;
        let mut added_inbox = 0;
        let mut fetched = 0u64;
        let span = 0.7 / FolderRole::ALL.len() as f64;
        let mut inbox = None;
        for (i, role) in FolderRole::ALL.into_iter().enumerate() {
            let Some((folder, remote)) = folders
                .iter()
                .find(|f| f.role == Some(role))
                .and_then(|f| f.remote_id.clone().map(|r| (f.id, r)))
            else {
                continue;
            };
            if role == FolderRole::Inbox {
                inbox = Some(folder);
            }
            let round = self
                .graph_delta_round(
                    &account.id,
                    &token,
                    folder,
                    &remote,
                    FIRST_SYNC_DAYS,
                    ROLE_DELTA_PAGES,
                    &|pages, so_far| {
                        report(p(
                            0.05 + span
                                * (i as f64 + (pages as f64 / ROLE_DELTA_PAGES as f64).min(0.95)),
                            SyncStage::Headers,
                            fetched + so_far,
                            fetched + so_far,
                        ))
                    },
                )
                .await?;
            fetched += round.fetched;
            if role == FolderRole::Inbox && !round.first_sync {
                added_inbox += round.added;
            }
        }
        let pending = match inbox {
            Some(inbox) if !full => self.cache.unscanned(inbox, SCAN_PER_SYNC)?,
            _ => Vec::new(),
        };
        let mut log = ScanLog::start("microsoft", pending.len());
        let (graph, token_ref) = (&self.graph, &token);
        // Downloads run a few at a time, in order; each is checked as it arrives.
        let mut downloads = futures::StreamExt::enumerate(futures::StreamExt::buffered(
            futures::StreamExt::map(
                futures::stream::iter(
                    pending
                        .iter()
                        .filter_map(|m| m.remote_id.clone().map(|remote| (m.id, remote)))
                        .collect::<Vec<_>>(),
                ),
                move |(id, remote): (i64, String)| async move {
                    let started = Instant::now();
                    let raw = graph.mime(token_ref, &remote).await;
                    (id, started, started.elapsed(), raw)
                },
            ),
            GRAPH_SCAN_CONCURRENCY,
        ));
        while let Some((i, (id, started, fetch, raw))) =
            futures::StreamExt::next(&mut downloads).await
        {
            if self.scan_yields(full) {
                log.yielded(i);
                break;
            }
            report(p(
                0.75 + 0.25 * i as f64 / pending.len() as f64,
                SyncStage::Scanning,
                fetched,
                fetched,
            ));
            match raw {
                Ok(raw) => {
                    let size = raw.len();
                    let fault = self.scan_message(id, raw).await?;
                    log.scanned(i, started, fetch, size, fault);
                }
                // Microsoft stopped answering: the rest waits for the next sync.
                Err(e) if e.code == codes::CONNECT_FAILED => {
                    log.fetch_failed(i, started, e.code);
                    break;
                }
                Err(e) => log.fetch_failed(i, started, e.code),
            }
        }
        log.end();
        Ok((added_inbox, fetched))
    }

    /// One delta round of a Graph folder: from its stored link, or a new round over the last
    /// `first_days` days. Stops after `max_pages` pages and resumes from there next time.
    #[allow(clippy::too_many_arguments)]
    async fn graph_delta_round(
        &self,
        account: &str,
        token: &str,
        folder: FolderId,
        remote: &str,
        first_days: i64,
        max_pages: usize,
        on_page: &(dyn Fn(usize, u64) + Sync),
    ) -> MailResult<DeltaRound> {
        let since = (chrono::Utc::now() - chrono::Duration::days(first_days))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let state = self.cache.folder_state(folder)?;
        let mut round = DeltaRound {
            first_sync: state.is_none(),
            ..DeltaRound::default()
        };
        let mut link = state.and_then(|s| s.delta_link);
        let mut pages = 0;
        loop {
            let page = self
                .graph
                .delta(token, remote, link.as_deref(), &since)
                .await?;
            let mut removed = Vec::new();
            for m in &page.messages {
                if m.removed.is_some() {
                    removed.push(m.id.clone());
                    continue;
                }
                let (_, new) = self
                    .cache
                    .upsert_header(account, folder, &graph_header(m))?;
                if new {
                    round.added += 1;
                }
                round.fetched += 1;
            }
            self.cache.remove_remote_ids(account, &removed)?;
            pages += 1;
            on_page(pages, round.fetched);
            match (page.next_link, page.delta_link) {
                // Continue later from where we stopped (big first syncs).
                (Some(next), _) if pages >= max_pages => {
                    link = Some(next);
                    break;
                }
                (Some(next), _) => link = Some(next),
                (None, delta) => {
                    link = delta;
                    break;
                }
            }
        }
        self.cache.set_folder_state(
            folder,
            &FolderState {
                uid_validity: None,
                highest_modseq: None,
                delta_link: link,
            },
        )?;
        Ok(round)
    }

    /// Syncs one custom folder (when the user opens it, or syncs while it is open) and scans
    /// its newest unscanned messages so their verdicts show. Role folders sync with every account
    /// sync, so their keys are a no-op here; a folder already syncing is not synced twice. It
    /// waits for a running sync of the same account, after which a folder that sync removed is a
    /// no-op.
    pub async fn sync_folder(&self, key: FolderKey) -> MailResult<SyncOutcome> {
        let nothing = SyncOutcome { added: 0 };
        let FolderKey::Custom(id) = key else {
            return Ok(nothing);
        };
        let folder = self
            .cache
            .folder(id)?
            .ok_or_else(|| MailError::not_found("The folder"))?;
        let account = self.account(&folder.account_id)?;
        let Some(_syncing) = SyncingFolder::enter(&self.syncing, id) else {
            return Ok(nothing);
        };
        let lock = self.account_lock(&account.id);
        let _account = lock.lock().await;
        let Some(folder) = self.cache.folder(id)? else {
            return Ok(nothing);
        };
        let Some(remote) = folder.remote_id.filter(|_| folder.selectable) else {
            return Ok(nothing);
        };
        let result = self.sync_custom_folder(&account, id, &remote).await;
        self.events.mail_changed();
        result
    }

    async fn sync_custom_folder(
        &self,
        account: &AccountConfig,
        id: FolderId,
        remote: &str,
    ) -> MailResult<SyncOutcome> {
        let first_sync = self.cache.folder_state(id)?.is_none();
        let added = match &account.kind {
            AccountKind::Imap(_) => {
                let client = self.imap_client(account).await?;
                let outcome = client
                    .sync_folder(
                        &self.cache,
                        &account.id,
                        id,
                        remote,
                        CUSTOM_FIRST_HEADERS,
                        |_, _| {},
                    )
                    .await?;
                if let Ok(counts) = client
                    .folder_counts(&[remote.to_string()], STATUS_BUDGET)
                    .await
                    && let Some((_, unread, total)) = counts.first()
                {
                    self.cache.set_folder_counts(id, *unread, *total)?;
                }
                for message in self.cache.unscanned(id, SCAN_PER_SYNC)? {
                    if let Some(uid) = message.uid
                        && let Ok(raw) = client.fetch_raw(remote, uid).await
                    {
                        self.scan_message(message.id, raw).await?;
                    }
                }
                outcome.added
            }
            AccountKind::Microsoft { .. } => {
                let token = self.access_token(account).await?;
                let round = self
                    .graph_delta_round(
                        &account.id,
                        &token,
                        id,
                        remote,
                        CUSTOM_FIRST_DAYS,
                        CUSTOM_DELTA_PAGES,
                        &|_, _| {},
                    )
                    .await?;
                for message in self.cache.unscanned(id, SCAN_PER_SYNC)? {
                    if let Some(remote_id) = &message.remote_id
                        && let Ok(raw) = self.graph.mime(&token, remote_id).await
                    {
                        self.scan_message(message.id, raw).await?;
                    }
                }
                round.added
            }
        };
        Ok(SyncOutcome {
            added: if first_sync { 0 } else { added },
        })
    }

    /// Detector limits for one account, including whose `Authentication-Results` are trusted:
    /// a sender is "verified" only when the account's own provider stamped dmarc=pass.
    fn limits_for(&self, account_id: &str) -> InspectLimits {
        let mut limits = InspectLimits::default();
        if let Ok(account) = self.account(account_id) {
            match &account.kind {
                AccountKind::Microsoft { .. } => {
                    limits.trusted_auth_servers = MICROSOFT_AUTH_SERVERS
                        .iter()
                        .map(|s| s.to_string())
                        .collect();
                    // Exchange Online stamps its verdict without an authserv-id; messages read
                    // through Graph come from that mailbox, never straight from the Internet.
                    limits.trust_unnamed_auth_results = true;
                }
                AccountKind::Imap(settings) => {
                    limits.trusted_auth_servers = imap_auth_servers(settings);
                }
            }
        }
        limits
    }

    fn limits_for_message(&self, id: i64) -> MailResult<InspectLimits> {
        let account = self
            .cache
            .get(id)?
            .map(|m| m.account_id)
            .unwrap_or_default();
        Ok(self.limits_for(&account))
    }

    /// Checks a message and stores the result with its raw copy. A fault in the inspector stores
    /// [`Inspection::unchecked_failure`] instead of propagating.
    fn store_inspection(&self, id: i64, raw: &[u8]) -> MailResult<Inspection> {
        let limits = self.limits_for_message(id)?;
        let inspection = catch_inspection(|| tabellarius_mail_security::inspect(raw, &limits))
            .unwrap_or_else(|| {
                tracing::info!("{}", InspectionFault::Panicked.code());
                Inspection::unchecked_failure()
            });
        self.save_inspection(id, raw, &inspection)?;
        Ok(inspection)
    }

    /// A sync scan's check of one message: off the async worker and bounded by
    /// [`INSPECTION_TIMEOUT`], so no single message can stop or stall a sync. A fault or timeout
    /// stores [`Inspection::unchecked_failure`] (the message counts as scanned and is not fetched
    /// again) and is returned for the scan's diagnostics.
    async fn scan_message(&self, id: i64, raw: Vec<u8>) -> MailResult<Option<InspectionFault>> {
        let limits = self.limits_for_message(id)?;
        let raw = Arc::new(raw);
        let input = Arc::clone(&raw);
        let checked = inspect_bounded(
            move || tabellarius_mail_security::inspect(&input, &limits),
            INSPECTION_TIMEOUT,
        )
        .await;
        let (inspection, fault) = match checked {
            Ok(inspection) => (inspection, None),
            Err(fault) => {
                tracing::info!("{}", fault.code());
                (Inspection::unchecked_failure(), Some(fault))
            }
        };
        self.save_inspection(id, &raw, &inspection)?;
        Ok(fault)
    }

    fn save_inspection(&self, id: i64, raw: &[u8], inspection: &Inspection) -> MailResult<()> {
        let json = serde_json::to_string(inspection).map_err(MailError::storage)?;
        self.cache.store_body(id, raw, &json, &inspection.preview)
    }

    // ---- reading ---------------------------------------------------------------------------

    fn to_dto(m: &CachedMessage, trusted: &TrustedSet) -> MessageDto {
        Self::dto_with(m, Self::parsed_inspection(m), trusted)
    }

    fn parsed_inspection(m: &CachedMessage) -> Option<Inspection> {
        m.inspection
            .as_deref()
            .and_then(|j| serde_json::from_str(j).ok())
    }

    /// The list item of `m` with its stored inspection already parsed (`inspection`).
    fn dto_with(
        m: &CachedMessage,
        mut inspection: Option<Inspection>,
        trusted: &TrustedSet,
    ) -> MessageDto {
        let trusted_sender = trusted.contains(&m.account_id, &m.from_email);
        let date = chrono::DateTime::from_timestamp(m.date, 0)
            .unwrap_or_default()
            .to_rfc3339();
        MessageDto {
            id: m.id.to_string(),
            account_id: m.account_id.clone(),
            folder: m.folder_key(),
            date,
            from: AddressDto {
                name: if m.from_name.is_empty() {
                    m.from_email.clone()
                } else {
                    m.from_name.clone()
                },
                email: m.from_email.clone(),
            },
            to: m.to.clone(),
            cc: m.cc.clone(),
            subject: if m.subject.is_empty() {
                "(no subject)".into()
            } else {
                m.subject.clone()
            },
            preview: m.preview.clone(),
            body_loaded: inspection.is_some() || m.local_only,
            inspected: inspection.is_some(),
            unread: m.unread,
            flagged: m.flagged,
            verified: inspection.as_ref().is_some_and(|i| i.verified),
            security: inspection
                .as_ref()
                .and_then(|i| effective_security(i, m, trusted_sender)),
            attachments: inspection
                .as_mut()
                .map(|i| std::mem::take(&mut i.attachments))
                .unwrap_or_default(),
            images: inspection
                .as_mut()
                .map(|i| std::mem::take(&mut i.images))
                .unwrap_or_default(),
            invite: inspection.and_then(|i| i.invite),
            trusted_sender,
            draft_text: m.draft_text.clone(),
        }
    }

    /// Every cached message, newest first. Each stored inspection is parsed once.
    pub fn messages(&self) -> MailResult<Vec<MessageDto>> {
        let trusted = self.trusted_set()?;
        let list = self.cache.list()?;
        let mut out = Vec::with_capacity(list.len());
        for m in &list {
            let mut inspection = Self::parsed_inspection(m);
            // Results stored before authentication was read: a trusted sender's message is
            // scanned again from its cached raw copy (no network) so trust never skips the
            // spoofing check.
            if inspection.as_ref().is_some_and(|i| !i.auth_checked)
                && trusted.contains(&m.account_id, &m.from_email)
                && let Some(raw) = self.cache.raw(m.id)?
                && !raw.is_empty()
            {
                inspection = Some(self.store_inspection(m.id, &raw)?);
            }
            out.push(Self::dto_with(m, inspection, &trusted));
        }
        Ok(out)
    }

    /// Every folder of every account, in account order (see `FolderDto`).
    pub fn folders(&self) -> MailResult<Vec<FolderDto>> {
        let folders = self.cache.folders()?;
        let keys: HashMap<FolderId, FolderKey> = folders.iter().map(|f| (f.id, f.key())).collect();
        Ok(self
            .all_accounts()
            .iter()
            .flat_map(|a| folders.iter().filter(move |f| f.account_id == a.id))
            .map(|f| FolderDto {
                key: f.key(),
                account_id: f.account_id.clone(),
                role: f.role,
                name: f.name.clone(),
                parent_key: f.parent.and_then(|p| keys.get(&p).copied()),
                selectable: f.selectable,
                subscribed: f.subscribed,
                unread: f.unread,
                total: f.total,
                synced: f.last_synced_at.is_some(),
            })
            .collect())
    }

    fn trusted_set(&self) -> MailResult<TrustedSet> {
        Ok(TrustedSet(
            self.cache
                .trusted_senders()?
                .into_iter()
                .map(|t| (t.account_id, t.address))
                .collect(),
        ))
    }

    // ---- trusted senders -------------------------------------------------------------------

    /// Every trusted sender of every account.
    pub fn trusted_senders(&self) -> MailResult<Vec<TrustedSenderDto>> {
        Ok(self
            .cache
            .trusted_senders()?
            .into_iter()
            .map(|t| TrustedSenderDto {
                account_id: t.account_id,
                address: t.address,
                added_at: chrono::DateTime::from_timestamp(t.added_at, 0)
                    .unwrap_or_default()
                    .to_rfc3339(),
            })
            .collect())
    }

    fn trusted_address(&self, account_id: &str, address: &str) -> MailResult<String> {
        self.account(account_id)?;
        normalize_address(address)
            .ok_or_else(|| MailError::invalid("That is not a single email address."))
    }

    /// Trusts every message (existing and future) of this account whose From address is exactly
    /// this one (normalized). Applied when messages are read; nothing is rescanned.
    pub fn trust_sender(&self, account_id: &str, address: &str) -> MailResult<()> {
        let address = self.trusted_address(account_id, address)?;
        self.cache.trust_sender(account_id, &address, now_secs())?;
        self.events.mail_changed();
        Ok(())
    }

    pub fn untrust_sender(&self, account_id: &str, address: &str) -> MailResult<()> {
        let address = self.trusted_address(account_id, address)?;
        self.cache.untrust_sender(account_id, &address)?;
        self.events.mail_changed();
        Ok(())
    }

    fn message(&self, id: &str) -> MailResult<CachedMessage> {
        self.cache
            .get(parse_id(id)?)?
            .ok_or_else(|| MailError::not_found("The message"))
    }

    async fn fetch_raw(&self, m: &CachedMessage) -> MailResult<Vec<u8>> {
        if let Some(raw) = self.cache.raw(m.id)? {
            return Ok(raw);
        }
        let account = self.account(&m.account_id)?;
        match &account.kind {
            AccountKind::Imap(_) => {
                if m.size > tabellarius_mail_security::MAX_MESSAGE_BYTES as u64 {
                    return Err(MailError::new(
                        codes::TOO_LARGE,
                        "This message is too large to download safely.",
                    ));
                }
                let uid = m.uid.ok_or_else(|| MailError::new(codes::NOT_FOUND, "This message is still being filed on the server; try again after the next sync."))?;
                let path = self.imap_path(m.folder)?;
                self.imap_client(&account)
                    .await?
                    .fetch_raw(&path, uid)
                    .await
            }
            AccountKind::Microsoft { .. } => {
                let remote = m.remote_id.clone().ok_or_else(|| MailError::new(codes::NOT_FOUND, "This message is still being filed on the server; try again after the next sync."))?;
                let token = self.access_token(&account).await?;
                self.graph.mime(&token, &remote).await
            }
        }
    }

    /// The sanitized body and the detector's result (fetched and scanned on first open).
    pub async fn message_body(&self, id: &str) -> MailResult<MessageBodyDto> {
        let m = self.message(id)?;
        if m.local_only && m.inspection.is_none() {
            return Ok(MessageBodyDto {
                body: text_body(m.draft_text.as_deref().unwrap_or(&m.preview)),
                security: None,
                attachments: Vec::new(),
                images: Vec::new(),
                invite: None,
                verified: false,
                trusted_sender: false,
            });
        }
        let trusted_sender = self.trusted_set()?.contains(&m.account_id, &m.from_email);
        let stored = m
            .inspection
            .as_deref()
            .and_then(|j| serde_json::from_str::<Inspection>(j).ok());
        let inspection = match stored {
            // A trusted sender's result from before authentication was read: scanned again so
            // trust never skips the spoofing check (kept as it was if the message can't be fetched).
            Some(i) if trusted_sender && !i.auth_checked => match self.fetch_raw(&m).await {
                Ok(raw) => self.store_inspection(m.id, &raw)?,
                Err(_) => i,
            },
            Some(i) => i,
            None => match self.fetch_raw(&m).await {
                Ok(raw) => self.store_inspection(m.id, &raw)?,
                // Over 50 MiB: not downloaded; the result says so and is kept.
                Err(e) if e.code == codes::TOO_LARGE => {
                    let inspection = Inspection::too_large(m.size);
                    let json = serde_json::to_string(&inspection).map_err(MailError::storage)?;
                    self.cache
                        .store_body(m.id, &[], &json, &inspection.preview)?;
                    inspection
                }
                Err(e) => return Err(e),
            },
        };
        Ok(MessageBodyDto {
            security: effective_security(&inspection, &m, trusted_sender),
            body: inspection.body,
            attachments: inspection.attachments,
            images: inspection.images,
            invite: inspection.invite,
            verified: inspection.verified,
            trusted_sender,
        })
    }

    /// Saves an attachment into `dir` (the user's Downloads) under a non-clashing, sanitized name.
    /// Risky attachments are refused here too, not only in the UI.
    pub async fn save_attachment(&self, id: &str, index: usize, dir: &Path) -> MailResult<String> {
        let m = self.message(id)?;
        let raw = self.fetch_raw(&m).await?;
        let inspection = match m
            .inspection
            .as_deref()
            .and_then(|j| serde_json::from_str::<Inspection>(j).ok())
        {
            Some(i) => i,
            None => self.store_inspection(m.id, &raw)?,
        };
        let info = inspection
            .attachments
            .iter()
            .find(|a| a.index == index)
            .ok_or_else(|| MailError::not_found("The attachment"))?;
        if let Some(reason) = &info.blocked_reason {
            return Err(MailError::new(
                codes::ATTACHMENT_BLOCKED,
                format!("This attachment is blocked: {reason}"),
            ));
        }
        let (name, bytes) = tabellarius_mail_security::attachment_bytes(&raw, index)
            .ok_or_else(|| MailError::not_found("The attachment"))?;
        let name = safe_file_name(&name);
        std::fs::create_dir_all(dir).map_err(MailError::storage)?;
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
            _ => (name.clone(), String::new()),
        };
        for n in 0..1000 {
            let candidate = if n == 0 {
                name.clone()
            } else {
                format!("{stem} ({n}){ext}")
            };
            let path = dir.join(&candidate);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(&bytes).map_err(MailError::storage)?;
                    mark_of_the_web(&path);
                    return Ok(candidate);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(MailError::storage(e)),
            }
        }
        Err(MailError::storage("too many files with the same name"))
    }

    // ---- actions ---------------------------------------------------------------------------

    fn writable(&self, account: &AccountConfig) -> MailResult<()> {
        if account.can_modify() {
            Ok(())
        } else {
            Err(MailError::new(
                codes::READ_ONLY,
                format!(
                    "{} is connected read-only: the Microsoft app registration does not grant Mail.ReadWrite yet.",
                    account.email
                ),
            ))
        }
    }

    /// Groups messages by account, checking each account may be changed. IMAP messages moved
    /// by this app since the last sync get their new UID first (by Message-ID), so an action
    /// never silently skips them.
    async fn by_account(
        &self,
        ids: &[String],
    ) -> MailResult<Vec<(AccountConfig, Vec<CachedMessage>)>> {
        let numeric: Vec<i64> = ids.iter().map(|i| parse_id(i)).collect::<MailResult<_>>()?;
        let mut groups: Vec<(AccountConfig, Vec<CachedMessage>)> = Vec::new();
        for m in self.cache.get_many(&numeric)? {
            match groups.iter_mut().find(|(a, _)| a.id == m.account_id) {
                Some((_, list)) => list.push(m),
                None => {
                    let account = self.account(&m.account_id)?;
                    groups.push((account, vec![m]));
                }
            }
        }
        for (account, list) in &mut groups {
            if list.iter().any(|m| !m.local_only) {
                self.writable(account)?;
            }
            if !matches!(account.kind, AccountKind::Imap(_)) {
                continue;
            }
            for m in list.iter_mut().filter(|m| !m.local_only && m.uid.is_none()) {
                let client = self.imap_client(account).await?;
                let uid = match m.message_id.as_deref() {
                    Some(mid) => client.find_uid(&self.imap_path(m.folder)?, mid).await?,
                    None => None,
                };
                let uid = uid.ok_or_else(|| {
                    MailError::new(codes::NOT_FOUND, "This message is still being filed on the server; try again after the next sync.")
                })?;
                self.cache.set_uid(m.id, uid)?;
                m.uid = Some(uid);
            }
        }
        Ok(groups)
    }

    /// The IMAP mailbox path of a folder.
    fn imap_path(&self, folder: FolderId) -> MailResult<String> {
        self.cache
            .folder(folder)?
            .and_then(|f| f.remote_id)
            .ok_or_else(|| MailError::invalid("This folder is not on the server."))
    }

    /// An IMAP account's folder for a role and its mailbox path.
    async fn imap_role_folder(
        &self,
        account: &AccountConfig,
        client: &ImapClient,
        role: FolderRole,
    ) -> MailResult<(FolderId, String)> {
        if let Some(folder) = self.cache.role_folder(&account.id, role)?
            && let Some(path) = folder.remote_id
        {
            return Ok((folder.id, path));
        }
        self.refresh_imap_folders(account, client, true).await?;
        self.cache
            .role_folder(&account.id, role)?
            .and_then(|f| f.remote_id.map(|path| (f.id, path)))
            .ok_or_else(|| {
                MailError::invalid(format!(
                    "This account has no {} folder on the server.",
                    role.as_str()
                ))
            })
    }

    fn uids_by_folder(list: &[CachedMessage]) -> HashMap<FolderId, Vec<u32>> {
        let mut out: HashMap<FolderId, Vec<u32>> = HashMap::new();
        for m in list.iter().filter(|m| !m.local_only) {
            if let Some(uid) = m.uid {
                out.entry(m.folder).or_default().push(uid);
            }
        }
        out
    }

    pub async fn mark_read(&self, ids: &[String], read: bool) -> MailResult<()> {
        for (account, list) in self.by_account(ids).await? {
            let changed: Vec<i64> = list.iter().map(|m| m.id).collect();
            match &account.kind {
                AccountKind::Imap(_) => {
                    let client = self.imap_client(&account).await?;
                    for (folder, uids) in Self::uids_by_folder(&list) {
                        client
                            .set_seen(&self.imap_path(folder)?, &uids, read)
                            .await?;
                    }
                }
                AccountKind::Microsoft { .. } => {
                    let token = self.access_token(&account).await?;
                    for m in list.iter().filter(|m| !m.local_only) {
                        if let Some(remote) = &m.remote_id {
                            self.graph.set_read(&token, remote, read).await?;
                        }
                    }
                }
            }
            self.cache.set_unread(&changed, !read)?;
        }
        Ok(())
    }

    pub async fn set_flag(&self, id: &str, flagged: bool) -> MailResult<()> {
        for (account, list) in self.by_account(&[id.to_string()]).await? {
            let m = &list[0];
            if !m.local_only {
                match &account.kind {
                    AccountKind::Imap(_) => {
                        if let Some(uid) = m.uid {
                            let path = self.imap_path(m.folder)?;
                            self.imap_client(&account)
                                .await?
                                .set_flagged(&path, &[uid], flagged)
                                .await?;
                        }
                    }
                    AccountKind::Microsoft { .. } => {
                        if let Some(remote) = &m.remote_id {
                            let token = self.access_token(&account).await?;
                            self.graph.set_flag(&token, remote, flagged).await?;
                        }
                    }
                }
            }
            self.cache.set_flagged(m.id, flagged)?;
        }
        Ok(())
    }

    /// Moves messages to a role folder (each account's own) or to one account's custom folder
    /// (only that account's messages).
    pub async fn move_messages(&self, ids: &[String], target: FolderKey) -> MailResult<()> {
        let target = match target {
            FolderKey::Custom(id) => MoveTarget::Custom(
                self.cache
                    .folder(id)?
                    .filter(|f| f.selectable)
                    .ok_or_else(|| MailError::not_found("The folder"))?,
            ),
            FolderKey::Role(role) => MoveTarget::Role(role),
        };
        let groups = self.by_account(ids).await?;
        if let MoveTarget::Custom(folder) = &target
            && groups.iter().any(|(a, _)| a.id != folder.account_id)
        {
            return Err(MailError::invalid(
                "Messages can only be moved to a folder of their own account.",
            ));
        }
        for (account, list) in groups {
            let remote: Vec<&CachedMessage> = list.iter().filter(|m| !m.local_only).collect();
            if remote.is_empty() {
                let local = match &target {
                    MoveTarget::Custom(folder) => folder.id,
                    MoveTarget::Role(role) => self.cache.ensure_role_folder(&account.id, *role)?,
                };
                for m in &list {
                    self.cache.move_local(m.id, local)?;
                }
                continue;
            }
            match &account.kind {
                AccountKind::Imap(_) => {
                    let client = self.imap_client(&account).await?;
                    let (target_id, target_path) = match &target {
                        MoveTarget::Custom(folder) => folder.on_server()?,
                        MoveTarget::Role(role) => {
                            self.imap_role_folder(&account, &client, *role).await?
                        }
                    };
                    for m in list.iter().filter(|m| m.local_only) {
                        self.cache.move_local(m.id, target_id)?;
                    }
                    let owned: Vec<CachedMessage> = remote
                        .iter()
                        .filter(|m| m.folder != target_id)
                        .map(|m| (*m).clone())
                        .collect();
                    for (folder, uids) in Self::uids_by_folder(&owned) {
                        client
                            .move_to(&self.imap_path(folder)?, &uids, &target_path)
                            .await?;
                    }
                    for m in &owned {
                        self.cache.mark_moved(m.id, target_id, None)?;
                    }
                }
                AccountKind::Microsoft { .. } => {
                    let token = self.access_token(&account).await?;
                    let (target_id, destination) = match &target {
                        MoveTarget::Custom(folder) => folder.on_server()?,
                        MoveTarget::Role(role) => {
                            self.graph_folder(&account, &token, *role).await?
                        }
                    };
                    for m in list.iter().filter(|m| m.local_only) {
                        self.cache.move_local(m.id, target_id)?;
                    }
                    for m in remote.into_iter().filter(|m| m.folder != target_id) {
                        if let Some(remote_id) = &m.remote_id {
                            let new_id = self
                                .graph
                                .move_message(&token, remote_id, &destination)
                                .await?;
                            self.cache.mark_moved(m.id, target_id, Some(&new_id))?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// A Microsoft account's folder for a role and its Graph id.
    async fn graph_folder(
        &self,
        account: &AccountConfig,
        token: &str,
        role: FolderRole,
    ) -> MailResult<(FolderId, String)> {
        if let Some(folder) = self.cache.role_folder(&account.id, role)?
            && let Some(remote) = folder.remote_id
        {
            return Ok((folder.id, remote));
        }
        self.refresh_graph_folders(account, token, true).await?;
        self.cache
            .role_folder(&account.id, role)?
            .and_then(|f| f.remote_id.map(|remote| (f.id, remote)))
            .ok_or_else(|| {
                MailError::invalid(format!("This account has no {} folder.", role.as_str()))
            })
    }

    /// Deletes for good (the UI calls this for messages already in Trash, after its undo window).
    pub async fn delete_permanently(&self, ids: &[String]) -> MailResult<()> {
        for (account, list) in self.by_account(ids).await? {
            match &account.kind {
                AccountKind::Imap(_) => {
                    let client = self.imap_client(&account).await?;
                    for (folder, uids) in Self::uids_by_folder(&list) {
                        client
                            .delete_permanently(&self.imap_path(folder)?, &uids)
                            .await?;
                    }
                }
                AccountKind::Microsoft { .. } => {
                    let token = self.access_token(&account).await?;
                    for m in list.iter().filter(|m| !m.local_only) {
                        if let Some(remote) = &m.remote_id {
                            self.graph.delete_message(&token, remote).await?;
                        }
                    }
                }
            }
            self.cache
                .delete(&list.iter().map(|m| m.id).collect::<Vec<_>>())?;
        }
        Ok(())
    }

    /// The largest message this account may send: encoded MIME bytes for IMAP/SMTP, decoded
    /// files for Microsoft.
    fn message_limit(account: &AccountConfig) -> usize {
        match account.kind {
            AccountKind::Imap(_) => outgoing::IMAP_MAX_MESSAGE_BYTES,
            AccountKind::Microsoft { .. } => outgoing::GRAPH_MAX_MESSAGE_BYTES,
        }
    }

    /// What `decoded` bytes of files count against [`Self::message_limit`] (an estimate of the
    /// encoded size for IMAP/SMTP; the built message is measured before it is submitted).
    fn counted_size(account: &AccountConfig, decoded: usize) -> usize {
        match account.kind {
            AccountKind::Imap(_) => outgoing::mime_base64_len(decoded),
            AccountKind::Microsoft { .. } => decoded,
        }
    }

    /// Keeps a file attached in the composer in the local store until the draft is sent or
    /// discarded. Risky files (the detector's list) are refused, as are files over the account's
    /// message limit and files past the account's total of staged bytes.
    pub fn stage_attachment(
        &self,
        account_id: &str,
        name: &str,
        content_type: &str,
        data: &[u8],
    ) -> MailResult<StagedAttachmentDto> {
        let account = self.account(account_id)?;
        let content_type = outgoing::clean_content_type(content_type);
        let head = &data[..data.len().min(64)];
        let safe = safe_file_name(name);
        if let Some(reason) =
            tabellarius_mail_security::outgoing_attachment_risk(name, &content_type, head).or_else(
                || tabellarius_mail_security::outgoing_attachment_risk(&safe, &content_type, head),
            )
        {
            return Err(MailError::new(
                codes::ATTACHMENT_BLOCKED,
                format!("This file cannot be attached: {reason}"),
            ));
        }
        outgoing::check_size(
            Self::counted_size(&account, data.len()),
            Self::message_limit(&account),
        )?;
        outgoing::check_staged_total(self.cache.staged_bytes(&account.id)?, data.len())?;
        let id = self
            .cache
            .stage_file(&account.id, &safe, &content_type, data, now_secs())?;
        Ok(StagedAttachmentDto {
            id: id.to_string(),
            name: safe,
            size: data.len() as u64,
            content_type,
        })
    }

    /// Stages the attachments of a message being forwarded (the blocked ones are left out).
    pub async fn stage_forward_attachments(
        &self,
        message_id: &str,
        account_id: &str,
    ) -> MailResult<Vec<StagedAttachmentDto>> {
        let account = self.account(account_id)?;
        let m = self.message(message_id)?;
        let raw = self.fetch_raw(&m).await?;
        let inspection = match m
            .inspection
            .as_deref()
            .and_then(|j| serde_json::from_str::<Inspection>(j).ok())
        {
            Some(i) => i,
            None => self.store_inspection(m.id, &raw)?,
        };
        let mut staged = Vec::new();
        let mut total = 0;
        for info in inspection
            .attachments
            .iter()
            .filter(|a| a.blocked_reason.is_none())
        {
            let Some((_, bytes)) = tabellarius_mail_security::attachment_bytes(&raw, info.index)
            else {
                continue;
            };
            total += bytes.len();
            outgoing::check_size(
                Self::counted_size(&account, total),
                Self::message_limit(&account),
            )?;
            staged.push(self.stage_attachment(
                &account.id,
                &info.name,
                &info.content_type,
                &bytes,
            )?);
        }
        Ok(staged)
    }

    /// A local draft's bcc, HTML and attachments (to edit it again).
    pub fn draft_content(&self, id: &str) -> MailResult<DraftContentDto> {
        let m = self.message(id)?;
        if !m.local_only {
            return Err(MailError::not_found("The draft"));
        }
        let stored = self.cache.draft_content(m.id)?;
        let attachments = self
            .cache
            .staged_files(&m.account_id, Some(m.id), &stored.attachments, false)?
            .into_iter()
            .map(staged_dto)
            .collect();
        Ok(DraftContentDto {
            bcc: stored.bcc,
            html: stored.html,
            attachments,
            reply_to: stored.reply_to,
        })
    }

    fn staged_ids(ids: &[String]) -> MailResult<Vec<i64>> {
        if ids.len() > outgoing::MAX_ATTACHMENTS {
            return Err(MailError::invalid(format!(
                "Too many attachments ({} at most).",
                outgoing::MAX_ATTACHMENTS
            )));
        }
        ids.iter()
            .map(|id| {
                id.parse()
                    .map_err(|_| MailError::not_found("The attachment"))
            })
            .collect()
    }

    fn check_html(draft: &DraftInput) -> MailResult<()> {
        if draft
            .html
            .as_ref()
            .is_some_and(|h| h.len() > outgoing::MAX_HTML_BYTES)
        {
            return Err(MailError::new(
                codes::TOO_LARGE,
                "The message is too large (its images take too much space).",
            ));
        }
        Ok(())
    }

    pub fn save_draft(&self, draft: &DraftInput) -> MailResult<MessageDto> {
        let account = self.account(&draft.account_id)?;
        Self::check_html(draft)?;
        let attachments = Self::staged_ids(&draft.attachments)?;
        let existing = draft.draft_id.as_deref().map(parse_id).transpose()?;
        let drafts = self
            .cache
            .ensure_role_folder(&account.id, FolderRole::Drafts)?;
        let id = self.cache.save_local(
            existing,
            &account.id,
            drafts,
            now_secs(),
            (&account.display_name, &account.email),
            if draft.to.trim().is_empty() {
                "(no recipient)"
            } else {
                draft.to.trim()
            },
            draft.cc.trim(),
            if draft.subject.trim().is_empty() {
                "(no subject)"
            } else {
                draft.subject.trim()
            },
            &single_line(&draft.text, 200),
            Some(&draft.text),
            None,
            false,
        )?;
        self.cache.set_draft_content(
            id,
            &account.id,
            draft.bcc.trim(),
            draft.html.as_deref(),
            draft.reply_to.as_ref(),
            &attachments,
        )?;
        let trusted = self.trusted_set()?;
        self.cache
            .get(id)?
            .map(|m| Self::to_dto(&m, &trusted))
            .ok_or_else(|| MailError::not_found("The draft"))
    }

    pub fn discard_draft(&self, id: &str) -> MailResult<()> {
        let m = self.message(id)?;
        if !m.local_only {
            return Err(MailError::invalid("Only local drafts can be discarded."));
        }
        self.cache.delete(&[m.id])
    }

    // ---- signatures -------------------------------------------------------------------------

    /// Every signature and every account's defaults.
    pub fn signatures(&self) -> MailResult<SignaturesDto> {
        let signatures = self
            .cache
            .signatures()?
            .into_iter()
            .map(|s| SignatureDto {
                id: s.id.to_string(),
                account_id: s.account_id,
                name: s.name,
                html: s.html,
            })
            .collect();
        let defaults = self
            .cache
            .signature_defaults()?
            .into_iter()
            .map(|d| SignatureDefaultsDto {
                account_id: d.account_id,
                new_id: d.new_message.map(|id| id.to_string()),
                reply_id: d.reply.map(|id| id.to_string()),
            })
            .collect();
        Ok(SignaturesDto {
            signatures,
            defaults,
        })
    }

    /// Creates or updates a signature. Its HTML goes through the same allowlist as sent mail
    /// (embedded images checked and kept; nothing remote) before it is stored.
    pub fn save_signature(&self, input: &SignatureInput) -> MailResult<SignatureDto> {
        let account = self.account(&input.account_id)?;
        let name = crate::headers::clean(&input.name, outgoing::MAX_SIGNATURE_NAME_CHARS);
        if name.is_empty() {
            return Err(MailError::invalid("The signature needs a name."));
        }
        if input.html.len() > outgoing::MAX_SIGNATURE_HTML_BYTES {
            return Err(MailError::new(
                codes::TOO_LARGE,
                "The signature is too large (its images take too much space).",
            ));
        }
        let html = outgoing::sanitize_signature_html(&input.html)?;
        let existing = input.id.as_deref().map(parse_id).transpose()?;
        if existing.is_none()
            && self.cache.signature_count(&account.id)? >= outgoing::MAX_SIGNATURES_PER_ACCOUNT
        {
            return Err(MailError::invalid("This account has too many signatures."));
        }
        let id = self
            .cache
            .save_signature(existing, &account.id, &name, &html, now_secs())?
            .ok_or_else(|| MailError::not_found("The signature"))?;
        Ok(SignatureDto {
            id: id.to_string(),
            account_id: account.id,
            name,
            html,
        })
    }

    pub fn delete_signature(&self, id: &str) -> MailResult<()> {
        if self.cache.delete_signature(parse_id(id)?)? {
            Ok(())
        } else {
            Err(MailError::not_found("The signature"))
        }
    }

    /// Sets an account's default signature for new messages and for replies and forwards.
    pub fn set_signature_defaults(&self, defaults: &SignatureDefaultsDto) -> MailResult<()> {
        let account = self.account(&defaults.account_id)?;
        let id = |value: &Option<String>| value.as_deref().map(parse_id).transpose();
        let stored = crate::cache::SignatureDefaults {
            account_id: account.id,
            new_message: id(&defaults.new_id)?,
            reply: id(&defaults.reply_id)?,
        };
        if self.cache.set_signature_defaults(&stored)? {
            Ok(())
        } else {
            Err(MailError::not_found("The signature"))
        }
    }

    /// The body to send: the composer's HTML with its images as `cid:` parts, and the files.
    fn outgoing_body(
        &self,
        account: &AccountConfig,
        draft: &DraftInput,
        draft_row: Option<i64>,
    ) -> MailResult<(OutgoingBody, Vec<i64>)> {
        Self::check_html(draft)?;
        let ids = Self::staged_ids(&draft.attachments)?;
        let files = self
            .cache
            .staged_files(&account.id, draft_row, &ids, true)?;
        if files.len() != ids.len() {
            return Err(MailError::not_found("An attachment"));
        }
        let (html, inline) = match draft.html.as_deref() {
            Some(html) => {
                let (html, inline) = outgoing::prepare_html(html, smtp::domain_of(&account.email))?;
                (Some(outgoing::html_document(&html)), inline)
            }
            None => (None, Vec::new()),
        };
        let body = OutgoingBody {
            text: draft.text.clone(),
            html,
            inline,
            attachments: files
                .into_iter()
                .map(|f| OutgoingPart {
                    name: f.name,
                    content_type: f.content_type,
                    data: f.data.into(),
                    content_id: None,
                })
                .collect(),
        };
        outgoing::check_size(
            Self::counted_size(account, body.file_bytes()),
            Self::message_limit(account),
        )?;
        Ok((body, ids))
    }

    /// The original a reply or forward answers, when it is still in the store: its row and the
    /// thread headers (its Message-ID, and its References when its raw message is cached).
    fn original(&self, reply: Option<&ReplyRef>) -> Option<(CachedMessage, Thread)> {
        let reply = reply?;
        let m = self.message(&reply.message_id).ok()?;
        let in_reply_to = m.message_id.clone().filter(|id| !id.is_empty())?;
        let references = self
            .cache
            .raw(m.id)
            .ok()
            .flatten()
            .and_then(|raw| {
                let parsed = mail_parser::MessageParser::default().parse(&raw)?;
                parsed
                    .references()
                    .map(|list| list.iter().map(str::to_string).collect())
            })
            .unwrap_or_default();
        Some((
            m,
            Thread {
                in_reply_to,
                references,
            },
        ))
    }

    /// Sends now (the UI waits out its undo window first) and files a copy in Sent. Once the
    /// server took the message, local bookkeeping (draft removal, the Sent copy in the store)
    /// can only log: `None` is returned instead of an error, so nobody sends it again.
    pub async fn send(&self, draft: &DraftInput) -> MailResult<Option<MessageDto>> {
        let account = self.account(&draft.account_id)?;
        if !account.can_send() {
            return Err(MailError::new(
                codes::READ_ONLY,
                match account.kind {
                    AccountKind::Imap(_) => "This account has no outgoing (SMTP) server.".to_string(),
                    AccountKind::Microsoft { .. } => "Sending needs the Mail.Send permission, which the Microsoft app registration does not grant yet.".to_string(),
                },
            ));
        }
        let draft_row = draft
            .draft_id
            .as_deref()
            .and_then(|d| d.parse::<i64>().ok());
        let (body, staged) = self.outgoing_body(&account, draft, draft_row)?;
        let original = self.original(draft.reply_to.as_ref());
        let addressing = smtp::Addressing {
            from_name: &account.display_name,
            from_email: &account.email,
            to: &draft.to,
            cc: &draft.cc,
            bcc: &draft.bcc,
            subject: &draft.subject,
            thread: original.as_ref().map(|(_, thread)| thread),
        };
        let outgoing = match &account.kind {
            AccountKind::Imap(settings) => {
                let outgoing = smtp::build(&addressing, body)?;
                if outgoing.raw.len() > outgoing::IMAP_MAX_MESSAGE_BYTES {
                    return Err(MailError::new(
                        codes::TOO_LARGE,
                        format!(
                            "The message is too large to send from this account ({} MB at most, encoded).",
                            outgoing::IMAP_MAX_MESSAGE_BYTES / (1024 * 1024)
                        ),
                    ));
                }
                let smtp_settings = settings.smtp.clone().expect("can_send checked");
                let client = self.imap_client(&account).await?;
                smtp::send(
                    &smtp_settings,
                    &settings.username,
                    client.password(),
                    &outgoing,
                )
                .await?;
                if settings.save_sent_copy {
                    let filed = match self
                        .imap_role_folder(&account, &client, FolderRole::Sent)
                        .await
                    {
                        Ok((_, path)) => client.append_sent(&path, &outgoing.raw).await,
                        Err(e) => Err(e),
                    };
                    if let Err(e) = filed {
                        tracing::info!("could not file the sent copy: {}", e.message);
                    }
                }
                Some(outgoing)
            }
            AccountKind::Microsoft { .. } => {
                smtp::check_addressing(&addressing)?;
                let token = self.access_token(&account).await?;
                let addresses = |field: &str| -> MailResult<Vec<String>> {
                    Ok(smtp::parse_recipients(field)?
                        .into_iter()
                        .map(|m| m.email.to_string())
                        .collect())
                };
                let reply = original.as_ref().and_then(|(m, _)| {
                    let kind = draft.reply_to.as_ref()?.kind;
                    let remote = m
                        .remote_id
                        .as_deref()
                        .filter(|_| m.account_id == account.id)?;
                    Some((kind, remote))
                });
                self.graph
                    .send_mail(
                        &token,
                        &OutgoingGraphMessage {
                            to: &addresses(&draft.to)?,
                            cc: &addresses(&draft.cc)?,
                            bcc: &addresses(&draft.bcc)?,
                            subject: &draft.subject,
                            body: &body,
                            reply,
                        },
                        account.can_modify(),
                    )
                    .await?;
                // Sent: the local copy is built after the fact (moving the files, no copies).
                match smtp::build(&addressing, body) {
                    Ok(outgoing) => Some(outgoing),
                    Err(e) => {
                        tracing::warn!("sent, but the local copy could not be built: {}", e.code);
                        None
                    }
                }
            }
        };
        match self.file_sent(&account, draft, draft_row, &staged, outgoing.as_ref()) {
            Ok(dto) => Ok(dto),
            Err(e) => {
                tracing::warn!("sent, but the local store could not be updated: {}", e.code);
                self.events.mail_changed();
                Ok(None)
            }
        }
    }

    /// After a send: drops the draft and its files and keeps the Sent copy in the store.
    fn file_sent(
        &self,
        account: &AccountConfig,
        draft: &DraftInput,
        draft_row: Option<i64>,
        staged: &[i64],
        outgoing: Option<&smtp::Outgoing>,
    ) -> MailResult<Option<MessageDto>> {
        if let Some(draft_id) = draft_row {
            self.cache.delete(&[draft_id])?;
        }
        self.cache.delete_staged(staged)?;
        let Some(outgoing) = outgoing else {
            self.events.mail_changed();
            return Ok(None);
        };
        let sent = self
            .cache
            .ensure_role_folder(&account.id, FolderRole::Sent)?;
        let id = self.cache.save_local(
            None,
            &account.id,
            sent,
            now_secs(),
            (&account.display_name, &account.email),
            draft.to.trim(),
            draft.cc.trim(),
            if draft.subject.trim().is_empty() {
                "(no subject)"
            } else {
                draft.subject.trim()
            },
            &single_line(&draft.text, 200),
            None,
            Some(&outgoing.message_id),
            true,
        )?;
        self.store_inspection(id, &outgoing.raw)?;
        self.events.mail_changed();
        let trusted = self.trusted_set()?;
        self.cache
            .get(id)?
            .map(|m| Self::to_dto(&m, &trusted))
            .map(Some)
            .ok_or_else(|| MailError::not_found("The message"))
    }

    // ---- calendar --------------------------------------------------------------------------

    fn microsoft_accounts(&self) -> Vec<AccountConfig> {
        self.all_accounts()
            .into_iter()
            .filter(|a| matches!(a.kind, AccountKind::Microsoft { .. }))
            .collect()
    }

    /// Calendars and event instances of every Microsoft account between two instants.
    pub async fn calendar_load(&self, from: &str, to: &str) -> MailResult<CalendarData> {
        let from = chrono::DateTime::parse_from_rfc3339(from)
            .map_err(|_| MailError::invalid("Bad start."))?
            .to_utc();
        let to = chrono::DateTime::parse_from_rfc3339(to)
            .map_err(|_| MailError::invalid("Bad end."))?
            .to_utc();
        if to <= from || to - from > chrono::Duration::days(800) {
            return Err(MailError::invalid("The calendar range is not valid."));
        }
        let fmt = |d: chrono::DateTime<chrono::Utc>| d.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut data = CalendarData {
            calendars: Vec::new(),
            events: Vec::new(),
        };
        for account in self.microsoft_accounts() {
            let token = match self.access_token(&account).await {
                Ok(t) => t,
                Err(_) => continue,
            };
            let calendars = match self.graph.calendars(&token).await {
                Ok(c) => c,
                Err(e) => {
                    tracing::info!("calendars unavailable: {}", e.message);
                    continue;
                }
            };
            for cal in calendars {
                let color = cal
                    .hex_color
                    .clone()
                    .filter(|c| {
                        c.len() == 7
                            && c.starts_with('#')
                            && c[1..].chars().all(|h| h.is_ascii_hexdigit())
                    })
                    .unwrap_or_else(|| account.color.clone());
                data.calendars.push(serde_json::json!({
                    "id": calendar::scoped(&account.id, &cal.id),
                    "accountId": account.id,
                    "name": crate::headers::clean(&cal.name, 200),
                    "color": color,
                    "visible": true,
                    "isDefault": cal.is_default_calendar.unwrap_or(false),
                }));
                for e in self
                    .graph
                    .calendar_view(&token, &cal.id, &fmt(from), &fmt(to))
                    .await?
                {
                    if let Some(event) = calendar::event_from_graph(&account.id, &cal.id, &e) {
                        data.events.push(event);
                    }
                }
            }
        }
        Ok(data)
    }

    async fn calendar_account(
        &self,
        scoped_id: &str,
    ) -> MailResult<(AccountConfig, Zeroizing<String>, String)> {
        let (account_id, id) = calendar::unscope(scoped_id)?;
        let account = self.account(account_id)?;
        if !account.can_write_calendar() {
            return Err(MailError::new(
                codes::READ_ONLY,
                "This calendar is read-only.",
            ));
        }
        let token = self.access_token(&account).await?;
        Ok((account, token, id.to_string()))
    }

    /// The calendar id the UI knows an event by: the one it sent when it belongs to the same
    /// account, else the one Graph reports (`calendar.id`, read with the event).
    async fn calendar_for(
        &self,
        account: &AccountConfig,
        token: &str,
        id: &str,
        given: &str,
    ) -> MailResult<(String, Value)> {
        let known = calendar::unscope(given)
            .ok()
            .filter(|(a, _)| *a == account.id)
            .map(|(_, c)| c.to_string());
        let current = self.graph.get_event(token, id, known.is_none()).await?;
        let cal = match known {
            Some(cal) => cal,
            None => current
                .pointer("/calendar/id")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_string)
                .ok_or_else(|| MailError::protocol("the event's calendar is unknown"))?,
        };
        Ok((cal, current))
    }

    pub async fn calendar_create(
        &self,
        calendar_id: &str,
        draft: &EventDraftInput,
    ) -> MailResult<Value> {
        let (account, token, cal) = self.calendar_account(calendar_id).await?;
        let created = self
            .graph
            .create_event(&token, &cal, calendar::graph_event(draft)?)
            .await?;
        calendar::event_from_graph(&account.id, &cal, &created)
            .ok_or_else(|| MailError::protocol("created event unreadable"))
    }

    /// Changes an event: reads it as it is now, refuses unless the user organizes it, and sends
    /// only the fields the draft changes (see `calendar::graph_patch`), on condition that nobody
    /// changed it since it was read (`If-Match`, else `tabMailConflict`).
    pub async fn calendar_update(&self, uid: &str, draft: &EventDraftInput) -> MailResult<Value> {
        let (account, token, id) = self.calendar_account(uid).await?;
        let (cal, current) = self
            .calendar_for(&account, &token, &id, &draft.calendar_id)
            .await?;
        let patch = calendar::graph_patch(draft, &current)?;
        let updated = if patch.as_object().is_some_and(|p| p.is_empty()) {
            current
        } else {
            self.graph
                .update_event(&token, &id, patch, calendar::etag(&current))
                .await?
        };
        calendar::event_from_graph(&account.id, &cal, &updated)
            .ok_or_else(|| MailError::protocol("updated event unreadable"))
    }

    /// Moves/resizes an event in its own zone (organizer only), keeping its calendar.
    pub async fn calendar_move(&self, uid: &str, input: &EventMoveInput) -> MailResult<Value> {
        let (account, token, id) = self.calendar_account(uid).await?;
        let (cal, current) = self
            .calendar_for(&account, &token, &id, &input.calendar_id)
            .await?;
        let patch = calendar::graph_move(input, &current)?;
        let updated = self
            .graph
            .update_event(&token, &id, patch, calendar::etag(&current))
            .await?;
        calendar::event_from_graph(&account.id, &cal, &updated)
            .ok_or_else(|| MailError::protocol("moved event unreadable"))
    }

    pub async fn calendar_delete(&self, uid: &str) -> MailResult<()> {
        let (_, token, id) = self.calendar_account(uid).await?;
        self.graph.delete_event(&token, &id).await
    }

    pub async fn calendar_respond(
        &self,
        account_id: &str,
        ical_uid: &str,
        response: &str,
    ) -> MailResult<()> {
        let account = self.account(account_id)?;
        if !account.can_write_calendar() {
            return Err(MailError::new(
                codes::READ_ONLY,
                "This account's calendar is read-only.",
            ));
        }
        let action = calendar::response_action(response)?;
        let token = self.access_token(&account).await?;
        let event = self
            .graph
            .event_by_ical_uid(&token, ical_uid)
            .await?
            .ok_or_else(|| MailError::new(codes::NOT_FOUND, "The invitation is not in this account's calendar yet; try again after it syncs."))?;
        self.graph.respond(&token, &event, action).await?;
        self.events.calendar_changed();
        Ok(())
    }

    // ---- background ------------------------------------------------------------------------

    /// Starts the background work: a watcher per account (see `start_watcher`) and the resume
    /// detector, which syncs every account after the computer wakes from sleep.
    pub fn start_watchers(self: &Arc<Self>) {
        {
            let _watchers = self.watchers.lock().expect("watchers lock");
            self.background_on
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        for account in self.all_accounts() {
            self.start_watcher(&account);
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let engine = Arc::downgrade(self);
        let resume = runtime.spawn(watch::resume_loop(
            self.watch_timing(),
            std::time::SystemTime::now,
            move || {
                if let Some(engine) = engine.upgrade() {
                    engine.wake_all();
                }
            },
        ));
        let mut background = self.background.lock().expect("background lock");
        for old in background.drain(..) {
            old.abort();
        }
        background.push(resume);
    }

    /// Changes when background work runs (tests use short intervals). Applies to watchers
    /// started afterwards.
    pub fn set_watch_timing(&self, timing: WatchTiming) {
        *self.watch_timing.lock().expect("timing lock") = timing;
    }

    fn watch_timing(&self) -> WatchTiming {
        *self.watch_timing.lock().expect("timing lock")
    }

    /// The accounts with background work running.
    pub fn watching(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .watchers
            .lock()
            .expect("watchers lock")
            .keys()
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// Starts (or restarts) the account's watcher: a background sync every
    /// `WatchTiming::sync_every` and whenever woken, plus for IMAP an IDLE listener on the
    /// inbox that wakes it when the server reports a change.
    fn start_watcher(self: &Arc<Self>, account: &AccountConfig) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let timing = self.watch_timing();
        let wake = Arc::new(tokio::sync::Notify::new());
        let engine = Arc::downgrade(self);
        let id = account.id.clone();
        let mut tasks = vec![
            runtime.spawn(watch::sync_loop(timing, wake.clone(), move || {
                let (engine, id) = (engine.clone(), id.clone());
                async move {
                    match engine.upgrade() {
                        Some(engine) => engine.sync_quietly(&id).await,
                        None => SyncTick::Gone,
                    }
                }
            })),
        ];
        if matches!(account.kind, AccountKind::Imap(_)) {
            let changes = Arc::new(ImapChanges {
                engine: Arc::downgrade(self),
                id: account.id.clone(),
            });
            tasks.push(runtime.spawn(watch::change_loop(changes, wake.clone(), timing)));
        }
        // Replacing the old watcher drops it, which stops its tasks; after `shutdown` the new
        // one is dropped instead (`start_watchers` starts it again).
        let watcher = Watcher { tasks, wake };
        let mut watchers = self.watchers.lock().expect("watchers lock");
        let old = if self.background_on.load(std::sync::atomic::Ordering::SeqCst) {
            watchers.insert(account.id.clone(), watcher)
        } else {
            Some(watcher)
        };
        drop(watchers);
        drop(old);
    }

    /// Asks the account's watcher for a background sync now.
    fn wake(&self, id: &str) {
        if let Some(watcher) = self.watchers.lock().expect("watchers lock").get(id) {
            watcher.wake.notify_one();
        }
    }

    fn wake_all(&self) {
        for watcher in self.watchers.lock().expect("watchers lock").values() {
            watcher.wake.notify_one();
        }
    }

    /// The app window regained focus: syncs the accounts not synced in the last
    /// `WatchTiming::focus_stale` (repeated focus events therefore sync once).
    pub fn window_focused(&self) {
        let limit = self.watch_timing().focus_stale;
        let now = tokio::time::Instant::now();
        let last = self.last_synced.lock().expect("sync times").clone();
        for (id, watcher) in self.watchers.lock().expect("watchers lock").iter() {
            if watch::stale(last.get(id).copied(), now, limit) {
                watcher.wake.notify_one();
            }
        }
    }

    /// Stops every background task (each account's sync loop, with its pending busy retry, and
    /// IDLE listener; the resume detector) and keeps new ones from starting until
    /// `start_watchers` (app exit, or the update handoff pausing the engine). A sync already
    /// running stops at its next await.
    pub fn shutdown(&self) {
        let stopped = {
            let mut watchers = self.watchers.lock().expect("watchers lock");
            self.background_on
                .store(false, std::sync::atomic::Ordering::SeqCst);
            std::mem::take(&mut *watchers)
        };
        drop(stopped);
        for task in self.background.lock().expect("background lock").drain(..) {
            task.abort();
        }
    }
}

/// Authentication-Results stampers of Microsoft's mail service.
const MICROSOFT_AUTH_SERVERS: [&str; 3] =
    ["protection.outlook.com", "outlook.com", "microsoft.com"];

/// Whose Authentication-Results an IMAP account trusts: the preset's known stampers (Gmail:
/// mx.google.com), else the registrable domain of the configured IMAP host (last two labels;
/// a public-suffix list would be more exact). Loopback and IP hosts trust nobody.
/// The trusted senders as normalized `(account id, address)` pairs.
struct TrustedSet(HashSet<(String, String)>);

impl TrustedSet {
    /// Whether this From address (as received) is trusted for the account: exact match of the
    /// normalized address, never the display name or the domain alone.
    fn contains(&self, account_id: &str, from_email: &str) -> bool {
        !self.0.is_empty()
            && normalize_address(from_email)
                .is_some_and(|a| self.0.contains(&(account_id.to_string(), a)))
    }
}

/// The assessment the UI shows: the detector's, adjusted when the sender is trusted (unless the
/// stored result predates authentication reading, in which case it stays as the detector made it).
fn effective_security(
    inspection: &Inspection,
    m: &CachedMessage,
    trusted_sender: bool,
) -> Option<SecurityAssessment> {
    if trusted_sender && inspection.auth_checked {
        apply_trusted_sender(
            inspection.assessment.as_ref(),
            inspection.auth.as_ref(),
            &m.from_name,
            &m.from_email,
        )
    } else {
        inspection.assessment.clone()
    }
}

fn imap_auth_servers(settings: &ImapAccountSettings) -> Vec<String> {
    match settings.preset_id.as_deref() {
        Some("gmail") => return vec!["mx.google.com".into(), "google.com".into()],
        Some("icloud") => return vec!["icloud.com".into(), "apple.com".into()],
        _ => {}
    }
    let host = settings
        .imap
        .host
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if is_loopback_host(&host) || host.parse::<std::net::IpAddr>().is_ok() {
        return Vec::new();
    }
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() < 2 {
        return Vec::new();
    }
    vec![labels[labels.len() - 2..].join(".")]
}

fn graph_header(m: &crate::graph::GraphMessage) -> HeaderRow {
    let address = |r: &crate::graph::Recipient| r.email_address.address.clone().unwrap_or_default();
    let list = |rs: &[crate::graph::Recipient]| {
        rs.iter()
            .take(50)
            .map(address)
            .collect::<Vec<_>>()
            .join(", ")
    };
    HeaderRow {
        uid: None,
        remote_id: Some(m.id.clone()),
        message_id: m
            .internet_message_id
            .as_deref()
            .map(|i| i.trim_matches(|c| c == '<' || c == '>').to_string()),
        date: m
            .received_date_time
            .as_deref()
            .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
            .map(|d| d.timestamp())
            .unwrap_or_else(now_secs),
        from_name: crate::headers::clean(
            m.from
                .as_ref()
                .and_then(|f| f.email_address.name.as_deref())
                .unwrap_or(""),
            200,
        ),
        from_email: crate::headers::clean(&m.from.as_ref().map(address).unwrap_or_default(), 254),
        to: crate::headers::clean(&list(&m.to_recipients), 2000),
        cc: crate::headers::clean(&list(&m.cc_recipients), 2000),
        subject: crate::headers::clean(m.subject.as_deref().unwrap_or(""), 1000),
        size: 0,
        unread: !m.is_read.unwrap_or(false),
        flagged: m.flag.as_ref().and_then(|f| f.flag_status.as_deref()) == Some("flagged"),
        preview: single_line(m.body_preview.as_deref().unwrap_or(""), 200),
    }
}

/// Tags a saved attachment as downloaded from the Internet (Mark of the Web, zone 3), so
/// Windows SmartScreen, Office Protected View and other zone-aware tools treat it as untrusted.
/// The source URL is not recorded. Volumes without alternate data streams (FAT, exFAT) cannot
/// hold the mark; that is logged, not fatal.
#[cfg(windows)]
fn mark_of_the_web(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    if let Err(e) = std::fs::write(&stream, ZONE_IDENTIFIER) {
        tracing::warn!("could not mark a saved attachment as downloaded: {e}");
    }
}

#[cfg(not(windows))]
fn mark_of_the_web(_path: &Path) {}

/// Content of the `Zone.Identifier` stream: Internet zone, no referrer or host URL.
pub const ZONE_IDENTIFIER: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// A file name safe on Windows: no path parts, reserved characters or device names.
pub fn safe_file_name(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = leaf
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_or_invisible(*c))
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .take(150)
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if cleaned.is_empty() || cleaned.starts_with('.') || reserved {
        format!(
            "attachment-{}",
            if cleaned.is_empty() {
                "file".to_string()
            } else {
                cleaned.replace('.', "_")
            }
        )
    } else {
        cleaned
    }
}

fn is_bidi_or_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// How a Microsoft account keeps signed in.
enum MicrosoftCredential {
    /// Browser sign-in: the refresh token, kept in the credential store.
    RefreshToken(Zeroizing<String>),
    /// Windows account broker: its account id (no secret stored).
    Broker(String),
}

struct MicrosoftSignIn {
    access_token: Zeroizing<String>,
    expires_in: Option<u64>,
    granted_scopes: Vec<String>,
    credential: MicrosoftCredential,
}

/// The configured scopes, as granted scopes when the broker does not report them
/// (`offline_access` is a refresh-token matter, not a capability).
fn requested_scopes(scopes: &str) -> Vec<String> {
    scopes
        .split_whitespace()
        .filter(|s| !s.eq_ignore_ascii_case("offline_access"))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(id: i64, uid: Option<u32>, date: i64, unread: bool) -> CachedMessage {
        CachedMessage {
            id,
            account_id: "a1".into(),
            folder: FolderId(1),
            role: Some(FolderRole::Inbox),
            uid,
            remote_id: uid.is_none().then(|| format!("r{id}")),
            message_id: None,
            date,
            from_name: "Ana".into(),
            from_email: "ana@example.org".into(),
            to: String::new(),
            cc: String::new(),
            subject: "Hello".into(),
            unread,
            flagged: false,
            local_only: false,
            preview: String::new(),
            inspection: None,
            draft_text: None,
            size: 0,
        }
    }

    fn mark(newest_uid: Option<u32>, newest_date: Option<i64>) -> ArrivalMark {
        ArrivalMark {
            inbox: FolderId(1),
            max_id: 100,
            newest_uid,
            uid_validity: Some(1),
            newest_date,
        }
    }

    #[test]
    fn only_new_unread_inbox_mail_newer_than_what_was_known_is_an_arrival() {
        let imap = mark(Some(50), Some(1_000_000));
        assert!(is_arrival(&imap, &stored(101, Some(51), 1_000_100, true)));
        // Already read on another device.
        assert!(!is_arrival(&imap, &stored(101, Some(51), 1_000_100, false)));
        // Stored before the sync (an existing or adopted row).
        assert!(!is_arrival(&imap, &stored(100, Some(51), 1_000_100, true)));
        // Backfill: an older UID completing a cut-short first sync.
        assert!(!is_arrival(&imap, &stored(101, Some(12), 1_000_100, true)));
        // Another folder.
        let mut elsewhere = stored(101, Some(51), 1_000_100, true);
        elsewhere.folder = FolderId(2);
        assert!(!is_arrival(&imap, &elsewhere));
        // A local copy (sent or moved by this app).
        let mut local = stored(101, Some(51), 1_000_100, true);
        local.local_only = true;
        assert!(!is_arrival(&imap, &local));
        // An inbox that was empty: whatever arrives is new.
        assert!(is_arrival(
            &mark(None, None),
            &stored(101, Some(1), 5, true)
        ));
    }

    #[test]
    fn microsoft_mail_is_an_arrival_unless_older_than_the_inbox_had() {
        let graph = mark(None, Some(1_000_000));
        assert!(is_arrival(&graph, &stored(101, None, 1_000_500, true)));
        // Slightly out of order: still new.
        assert!(is_arrival(
            &graph,
            &stored(101, None, 1_000_000 - ARRIVAL_SLACK_SECS, true)
        ));
        // A resumed first sync bringing older mail: backfill.
        assert!(!is_arrival(&graph, &stored(101, None, 900_000, true)));
    }

    #[test]
    fn screening_follows_the_stored_verdict() {
        use tabellarius_mail_security::Verdict;
        let assessment = |verdict| SecurityAssessment {
            verdict,
            headline: String::new(),
            summary: String::new(),
            findings: Vec::new(),
            hidden_layers: Vec::new(),
        };
        assert_eq!(screening(None, false), Screening::Unchecked);
        assert_eq!(screening(None, true), Screening::Clean);
        assert_eq!(
            screening(Some(&assessment(Verdict::Informational)), true),
            Screening::Clean
        );
        assert_eq!(
            screening(Some(&assessment(Verdict::Caution)), true),
            Screening::Caution
        );
        assert_eq!(
            screening(Some(&assessment(Verdict::Suspicious)), true),
            Screening::Suspicious
        );
    }

    #[test]
    fn a_folder_syncs_once_at_a_time_and_leaves_the_set_when_its_guard_drops() {
        let set = StdMutex::new(HashSet::new());
        let id = FolderId(7);
        let first = SyncingFolder::enter(&set, id).expect("not syncing yet");
        assert!(SyncingFolder::enter(&set, id).is_none(), "already syncing");
        drop(first);
        assert!(set.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_cancelled_folder_sync_leaves_the_set() {
        let set = StdMutex::new(HashSet::new());
        let id = FolderId(7);
        let sync = async {
            let _syncing = SyncingFolder::enter(&set, id);
            std::future::pending::<()>().await;
        };
        // The caller gives up (a dropped future): the guard still runs.
        let timed_out = tokio::time::timeout(Duration::from_millis(10), sync).await;
        assert!(timed_out.is_err());
        assert!(set.lock().unwrap().is_empty());
        assert!(SyncingFolder::enter(&set, id).is_some());
    }

    #[test]
    fn a_panicked_folder_sync_leaves_the_set() {
        let set = StdMutex::new(HashSet::new());
        let id = FolderId(7);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _syncing = SyncingFolder::enter(&set, id);
            panic!("sync failed");
        }));
        assert!(outcome.is_err());
        assert!(SyncingFolder::enter(&set, id).is_some());
    }

    #[test]
    fn attachment_names_are_made_safe() {
        assert_eq!(safe_file_name("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(safe_file_name("report\u{202E}fdp.exe"), "reportfdp.exe");
        assert_eq!(safe_file_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(safe_file_name("CON.txt"), "attachment-CON_txt");
        assert_eq!(safe_file_name(""), "attachment-file");
        assert_eq!(safe_file_name("notes. "), "notes");
    }

    #[test]
    fn imap_accounts_trust_only_their_provider() {
        let settings = |host: &str, preset: Option<&str>| ImapAccountSettings {
            imap: ServerSettings {
                host: host.into(),
                port: 993,
                security: Security::Tls,
            },
            smtp: None,
            username: String::new(),
            save_sent_copy: true,
            preset_id: preset.map(str::to_string),
        };
        assert_eq!(
            imap_auth_servers(&settings("imap.gmail.com", Some("gmail"))),
            vec!["mx.google.com", "google.com"]
        );
        assert_eq!(
            imap_auth_servers(&settings("imap.mail.example.com", None)),
            vec!["example.com"]
        );
        assert!(imap_auth_servers(&settings("127.0.0.1", None)).is_empty());
        assert!(imap_auth_servers(&settings("localhost", None)).is_empty());
    }

    #[test]
    fn the_mark_of_the_web_is_the_internet_zone() {
        assert_eq!(ZONE_IDENTIFIER, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[test]
    fn plain_text_becomes_paragraphs() {
        let body = text_body("Hi\nthere\n\nBye");
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].inlines.len(), 3);
    }

    #[test]
    fn a_panicking_check_does_not_propagate() {
        assert!(catch_inspection(|| panic!("inspector bug")).is_none());
        assert!(catch_inspection(Inspection::unchecked_failure).is_some());
    }

    #[tokio::test]
    async fn a_scan_check_that_panics_or_hangs_is_a_fault_not_a_stall() {
        let long = Duration::from_secs(5);
        assert!(
            inspect_bounded(Inspection::unchecked_failure, long)
                .await
                .is_ok()
        );
        assert_eq!(
            Some(InspectionFault::Panicked),
            inspect_bounded(|| panic!("inspector bug"), long)
                .await
                .err()
        );
        let hung = || {
            std::thread::sleep(Duration::from_millis(300));
            Inspection::unchecked_failure()
        };
        assert_eq!(
            Some(InspectionFault::TimedOut),
            inspect_bounded(hung, Duration::from_millis(20)).await.err()
        );
    }
}
