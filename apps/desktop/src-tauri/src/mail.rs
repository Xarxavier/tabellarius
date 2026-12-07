//! Tauri commands and events over the mail engine (`tabellarius-mail`). Contract: "Mail engine"
//! in docs/ARCHITECTURE.md. Errors reach the UI as `{ code, message }`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;
use tabellarius_mail::calendar::{EventDraftInput, EventMoveInput};
use tabellarius_mail::model::{
    AccountDto, AccountSyncProgress, DraftContentDto, DraftInput, FolderDto, FolderKey,
    ImapAccountInput, MessageBodyDto, MessageDto, SignatureDefaultsDto, SignatureDto,
    SignatureInput, SignaturesDto, StagedAttachmentDto, TrustedSenderDto,
};
use tabellarius_mail::{
    BrokerAccount, CalendarData, CapabilitiesDto, Engine, EngineEvents, MailError, MailResult,
    SyncOutcome,
};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::store_lock::StoreLock;

pub const EVENT_SYNC_PROGRESS: &str = "mail://sync-progress";
pub const EVENT_MAIL_CHANGED: &str = "mail://changed";
pub const EVENT_CALENDAR_CHANGED: &str = "calendar://changed";
/// Windows could not sign in the account; the sign-in continues in the browser.
pub const EVENT_SIGN_IN_FALLBACK: &str = "mail://sign-in-fallback";

/// Codes of the engine's own availability (mirrored in the UI's error catalog).
pub mod codes {
    /// The store is not open yet (waiting for another copy of the app to release it).
    pub const STARTING: &str = "tabMailStarting";
    /// Another copy of the app kept the store; this one never opens it.
    pub const STORE_IN_USE: &str = "tabMailStoreInUse";
    /// Paused while the app hands over to its new version.
    pub const UPDATING: &str = "tabMailUpdating";
    /// Opening the store failed unexpectedly (a fault, or no answer within [`super::OPEN_DEADLINE`]);
    /// `mail_retry_open` tries again.
    pub const OPEN_FAILED: &str = "tabMailOpenFailed";
}

/// How long opening the store may take once its lock is held (unwrapping the key, SQLCipher,
/// schema checks). Past it, commands answer [`codes::OPEN_FAILED`] instead of "starting"; an
/// open that still finishes later replaces that answer.
pub const OPEN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

enum Slot {
    Starting,
    Open {
        engine: Arc<Engine>,
        _lock: StoreLock,
    },
    Paused {
        engine: Arc<Engine>,
        lock: StoreLock,
    },
    Failed(MailError),
}

/// The engine, once it could be opened (a broken cache or credential store leaves the error and
/// every command answers it). Opened only while this process holds the store lock.
pub struct MailState {
    slot: RwLock<Slot>,
    /// An opening thread is running (`begin_open` .. `opened`/`open_failed`).
    opening: AtomicBool,
    /// Which opening attempt is current, so a late deadline of an earlier one does nothing.
    attempt: AtomicU64,
}

impl MailState {
    /// Waiting for the store lock.
    pub fn starting() -> Self {
        Self {
            slot: RwLock::new(Slot::Starting),
            opening: AtomicBool::new(false),
            attempt: AtomicU64::new(0),
        }
    }

    fn slot(&self) -> std::sync::RwLockWriteGuard<'_, Slot> {
        self.slot.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts an opening attempt: only when none is running and the store is not open (first
    /// start, or a retry after a failure). Returns the attempt's number.
    pub fn begin_open(&self) -> Option<u64> {
        let mut slot = self.slot();
        if matches!(*slot, Slot::Open { .. } | Slot::Paused { .. })
            || self.opening.swap(true, Ordering::SeqCst)
        {
            return None;
        }
        *slot = Slot::Starting;
        Some(self.attempt.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Runs `open` under the held `lock` (a panic inside counts as a failure) and puts the
    /// result in place. Returns the engine when it opened.
    pub fn open_with(
        &self,
        lock: StoreLock,
        open: impl FnOnce() -> MailResult<Arc<Engine>>,
    ) -> Option<Arc<Engine>> {
        let engine = std::panic::catch_unwind(std::panic::AssertUnwindSafe(open))
            .unwrap_or_else(|_| Err(open_failed("Tabellarius could not open your mail.")));
        let opened = engine.as_ref().ok().cloned();
        self.opened(engine, lock);
        opened
    }

    /// Attempt `attempt` ended without opening (a fault outside `open_with`): commands answer
    /// [`codes::OPEN_FAILED`] unless something else was decided meanwhile.
    pub fn open_failed(&self, attempt: u64) {
        let mut slot = self.slot();
        if self.attempt.load(Ordering::SeqCst) != attempt {
            return;
        }
        if matches!(*slot, Slot::Starting) {
            *slot = Slot::Failed(open_failed("Tabellarius could not open your mail."));
        }
        self.opening.store(false, Ordering::SeqCst);
    }

    /// [`OPEN_DEADLINE`] passed for attempt `attempt` (counted once its lock was held): if it is
    /// still opening, commands answer [`codes::OPEN_FAILED`] from now on. True when it did.
    pub fn open_timed_out(&self, attempt: u64) -> bool {
        let mut slot = self.slot();
        if self.attempt.load(Ordering::SeqCst) != attempt || !matches!(*slot, Slot::Starting) {
            return false;
        }
        *slot = Slot::Failed(open_failed("Opening your mail is taking too long."));
        true
    }

    /// The engine opened (or failed to open) under `lock`; its background work starts now
    /// that it is in place (never while starting).
    pub fn opened(&self, engine: MailResult<Arc<Engine>>, lock: StoreLock) {
        let mut slot = self.slot();
        self.opening.store(false, Ordering::SeqCst);
        *slot = match engine {
            Ok(engine) => {
                start_background(&engine);
                Slot::Open {
                    engine,
                    _lock: lock,
                }
            }
            Err(error) => Slot::Failed(error),
        };
    }

    /// The store lock could not be taken: this copy does not open the store.
    pub fn store_in_use(&self) {
        *self.slot() = Slot::Failed(MailError::new(
            codes::STORE_IN_USE,
            "Another Tabellarius window is using your mail. Close it, then start Tabellarius again.",
        ));
        self.opening.store(false, Ordering::SeqCst);
    }

    fn engine(&self) -> MailResult<Arc<Engine>> {
        match &*self.slot.read().unwrap_or_else(PoisonError::into_inner) {
            Slot::Open { engine, .. } => Ok(engine.clone()),
            Slot::Starting => Err(MailError::new(
                codes::STARTING,
                "Tabellarius is still opening your mail.",
            )),
            Slot::Paused { .. } => Err(MailError::new(
                codes::UPDATING,
                "Tabellarius is restarting to finish the update.",
            )),
            Slot::Failed(error) => Err(error.clone()),
        }
    }

    /// Stops background work and refuses commands (the update handoff); keeps the store lock.
    pub fn pause(&self) {
        let mut slot = self.slot();
        *slot = match std::mem::replace(&mut *slot, Slot::Starting) {
            Slot::Open { engine, _lock } => {
                engine.shutdown();
                Slot::Paused {
                    engine,
                    lock: _lock,
                }
            }
            other => other,
        };
    }

    /// Undoes [`MailState::pause`] (the handoff failed).
    pub fn resume(&self) {
        let mut slot = self.slot();
        *slot = match std::mem::replace(&mut *slot, Slot::Starting) {
            Slot::Paused { engine, lock } => {
                // Synchronously, under the slot lock: a later pause always finds it started.
                start_background(&engine);
                Slot::Open {
                    engine,
                    _lock: lock,
                }
            }
            other => other,
        };
    }

    /// The window came back to the front: syncs accounts not synced recently (only while open).
    pub fn window_focused(&self) {
        if let Ok(engine) = self.engine() {
            engine.window_focused();
        }
    }

    /// At exit: stops the engine's background work.
    pub fn shutdown(&self) {
        if let Slot::Open { engine, .. } | Slot::Paused { engine, .. } = &*self.slot() {
            engine.shutdown();
        }
    }
}

fn open_failed(message: &str) -> MailError {
    MailError::new(codes::OPEN_FAILED, message)
}

/// Starts the engine's background work (watchers, resume detector) on the app's async runtime,
/// from any thread.
fn start_background(engine: &Arc<Engine>) {
    let runtime = tauri::async_runtime::handle();
    let _entered = runtime.inner().enter();
    engine.start_watchers();
}

/// Forwards engine notifications as Tauri events.
pub struct TauriEvents(pub AppHandle);

impl EngineEvents for TauriEvents {
    fn sync_progress(&self, progress: &[AccountSyncProgress]) {
        let _ = self.0.emit(EVENT_SYNC_PROGRESS, progress);
    }
    fn mail_changed(&self) {
        let _ = self.0.emit(EVENT_MAIL_CHANGED, ());
    }
    fn calendar_changed(&self) {
        let _ = self.0.emit(EVENT_CALENDAR_CHANGED, ());
    }
    fn sign_in_fallback(&self) {
        let _ = self.0.emit(EVENT_SIGN_IN_FALLBACK, ());
    }
    fn new_mail(&self, arrivals: &[tabellarius_mail::model::NewMessage]) {
        if let Some(center) = self.0.try_state::<crate::notify::NotifyCenter>() {
            center.new_mail(arrivals);
        }
    }
}

/// Runs `work` on the engine on a blocking-pool thread: commands that read or write the local
/// store never run on the main thread (sync Tauri commands do), so a slow query never freezes
/// the window.
async fn on_engine<T: Send + 'static>(
    state: &MailState,
    work: impl FnOnce(&Engine) -> MailResult<T> + Send + 'static,
) -> MailResult<T> {
    let engine = state.engine()?;
    tauri::async_runtime::spawn_blocking(move || work(&engine))
        .await
        .map_err(|_| MailError::storage("a mail store task stopped"))?
}

/// Logged once: the first message list answered (start-up timing; a count, no content).
static FIRST_LIST_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn folder(key: &str) -> MailResult<FolderKey> {
    FolderKey::parse(key).ok_or_else(|| MailError::invalid("Unknown folder."))
}

#[tauri::command]
pub fn mail_capabilities(state: State<'_, MailState>) -> MailResult<CapabilitiesDto> {
    Ok(state.engine()?.capabilities())
}

#[tauri::command]
pub async fn mail_accounts(state: State<'_, MailState>) -> MailResult<Vec<AccountDto>> {
    on_engine(&state, |engine| Ok(engine.accounts())).await
}

#[tauri::command]
pub async fn mail_add_imap_account(
    input: ImapAccountInput,
    state: State<'_, MailState>,
) -> MailResult<AccountDto> {
    state.engine()?.add_imap_account(input).await
}

/// Without arguments: the browser sign-in. `windowsAccountId`: that account connected to
/// Windows (silently when possible, else the Windows dialog). `windowsPicker: true`: the Windows
/// dialog for a personal account.
#[tauri::command]
pub async fn mail_add_microsoft_account(
    windows_account_id: Option<String>,
    windows_picker: Option<bool>,
    state: State<'_, MailState>,
) -> MailResult<AccountDto> {
    let engine = state.engine()?;
    match (windows_account_id, windows_picker.unwrap_or(false)) {
        (Some(id), _) => engine.add_windows_account(Some(&id)).await,
        (None, true) => engine.add_windows_account(None).await,
        (None, false) => engine.add_microsoft_account(None).await,
    }
}

/// Microsoft accounts connected to Windows that can be added (empty when unavailable).
#[tauri::command]
pub async fn mail_windows_accounts(state: State<'_, MailState>) -> MailResult<Vec<BrokerAccount>> {
    Ok(state.engine()?.windows_accounts().await)
}

#[tauri::command]
pub fn mail_cancel_sign_in(state: State<'_, MailState>) -> MailResult<()> {
    state.engine()?.cancel_sign_in();
    Ok(())
}

#[tauri::command]
pub async fn mail_remove_account(
    account_id: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.remove_account(&account_id).await
}

#[tauri::command]
pub async fn mail_sync(state: State<'_, MailState>) -> MailResult<SyncOutcome> {
    state.engine()?.sync_all().await
}

/// Every folder of every account (custom folders included; see `FolderDto`).
#[tauri::command]
pub async fn mail_folders(state: State<'_, MailState>) -> MailResult<Vec<FolderDto>> {
    on_engine(&state, Engine::folders).await
}

/// Syncs one custom folder now (opening it, or a manual sync while it is open).
#[tauri::command]
pub async fn mail_sync_folder(key: String, state: State<'_, MailState>) -> MailResult<SyncOutcome> {
    state.engine()?.sync_folder(folder(&key)?).await
}

#[tauri::command]
pub async fn mail_messages(state: State<'_, MailState>) -> MailResult<Vec<MessageDto>> {
    let started = std::time::Instant::now();
    let list = on_engine(&state, Engine::messages).await?;
    if !FIRST_LIST_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::info!(
            count = list.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            since_start_ms = crate::diagnostics::since_start_ms(),
            "startup: first message list"
        );
    }
    Ok(list)
}

#[tauri::command]
pub async fn mail_message_body(
    id: String,
    state: State<'_, MailState>,
) -> MailResult<MessageBodyDto> {
    state.engine()?.message_body(&id).await
}

#[tauri::command]
pub async fn mail_mark_read(
    ids: Vec<String>,
    read: bool,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.mark_read(&ids, read).await
}

#[tauri::command]
pub async fn mail_set_flag(
    id: String,
    flagged: bool,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.set_flag(&id, flagged).await
}

#[tauri::command]
pub async fn mail_move(
    ids: Vec<String>,
    target: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.move_messages(&ids, folder(&target)?).await
}

#[tauri::command]
pub async fn mail_delete_permanently(
    ids: Vec<String>,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.delete_permanently(&ids).await
}

/// Trusts every message (existing and future) of the account from exactly this address.
#[tauri::command]
pub async fn mail_trust_sender(
    account_id: String,
    address: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    on_engine(&state, move |engine| {
        engine.trust_sender(&account_id, &address)
    })
    .await
}

#[tauri::command]
pub async fn mail_untrust_sender(
    account_id: String,
    address: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    on_engine(&state, move |engine| {
        engine.untrust_sender(&account_id, &address)
    })
    .await
}

#[tauri::command]
pub async fn mail_trusted_senders(
    state: State<'_, MailState>,
) -> MailResult<Vec<TrustedSenderDto>> {
    on_engine(&state, Engine::trusted_senders).await
}

#[tauri::command]
pub async fn mail_save_draft(
    draft: DraftInput,
    state: State<'_, MailState>,
) -> MailResult<MessageDto> {
    on_engine(&state, move |engine| engine.save_draft(&draft)).await
}

/// Every signature and every account's defaults.
#[tauri::command]
pub async fn mail_signatures(state: State<'_, MailState>) -> MailResult<SignaturesDto> {
    on_engine(&state, Engine::signatures).await
}

/// Creates or updates a signature; answers it as stored (sanitized).
#[tauri::command]
pub async fn mail_save_signature(
    signature: SignatureInput,
    state: State<'_, MailState>,
) -> MailResult<SignatureDto> {
    on_engine(&state, move |engine| engine.save_signature(&signature)).await
}

#[tauri::command]
pub async fn mail_delete_signature(id: String, state: State<'_, MailState>) -> MailResult<()> {
    on_engine(&state, move |engine| engine.delete_signature(&id)).await
}

#[tauri::command]
pub async fn mail_set_signature_defaults(
    defaults: SignatureDefaultsDto,
    state: State<'_, MailState>,
) -> MailResult<()> {
    on_engine(&state, move |engine| {
        engine.set_signature_defaults(&defaults)
    })
    .await
}

#[tauri::command]
pub async fn mail_discard_draft(id: String, state: State<'_, MailState>) -> MailResult<()> {
    on_engine(&state, move |engine| engine.discard_draft(&id)).await
}

/// The Sent copy, or `None` when the message went out but the local store could not keep it.
#[tauri::command]
pub async fn mail_send(
    draft: DraftInput,
    state: State<'_, MailState>,
) -> MailResult<Option<MessageDto>> {
    state.engine()?.send(&draft).await
}

/// A local draft's bcc, HTML and attachments (reopening it in the composer).
#[tauri::command]
pub async fn mail_draft(id: String, state: State<'_, MailState>) -> MailResult<DraftContentDto> {
    on_engine(&state, move |engine| engine.draft_content(&id)).await
}

/// A header the webview percent-encoded (`encodeURIComponent`), decoded.
fn header_value(request: &tauri::ipc::Request<'_>, name: &str) -> Option<String> {
    let value = request.headers().get(name)?.to_str().ok()?;
    url::form_urlencoded::parse(format!("v={value}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
}

/// Keeps a file attached in the composer in the local store. The body is the file's bytes (raw
/// IPC, no JSON); headers `x-account-id`, `x-file-name` and `x-content-type`, percent-encoded.
/// The webview reads files the user picked, dropped or pasted; it never names a path.
#[tauri::command]
pub async fn mail_stage_attachment(
    request: tauri::ipc::Request<'_>,
    state: State<'_, MailState>,
) -> MailResult<StagedAttachmentDto> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err(MailError::invalid("The file could not be read."));
    };
    let account = header_value(&request, "x-account-id").unwrap_or_default();
    let name = header_value(&request, "x-file-name").unwrap_or_default();
    let content_type = header_value(&request, "x-content-type").unwrap_or_default();
    state
        .engine()?
        .stage_attachment(&account, &name, &content_type, data)
}

/// Stages the attachments of a message being forwarded (blocked ones are left out).
#[tauri::command]
pub async fn mail_stage_forward_attachments(
    message_id: String,
    account_id: String,
    state: State<'_, MailState>,
) -> MailResult<Vec<StagedAttachmentDto>> {
    state
        .engine()?
        .stage_forward_attachments(&message_id, &account_id)
        .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    file_name: String,
}

/// Saves into the user's Downloads folder (the only place; the UI cannot choose a path).
#[tauri::command]
pub async fn mail_save_attachment(
    id: String,
    index: usize,
    app: AppHandle,
    state: State<'_, MailState>,
) -> MailResult<SavedFile> {
    let dir = app
        .path()
        .download_dir()
        .map_err(|_| MailError::invalid("The Downloads folder is not available."))?;
    let file_name = state.engine()?.save_attachment(&id, index, &dir).await?;
    Ok(SavedFile { file_name })
}

#[tauri::command]
pub async fn calendar_load(
    from: String,
    to: String,
    state: State<'_, MailState>,
) -> MailResult<CalendarData> {
    state.engine()?.calendar_load(&from, &to).await
}

#[tauri::command]
pub async fn calendar_create(
    calendar_id: String,
    draft: EventDraftInput,
    state: State<'_, MailState>,
) -> MailResult<Value> {
    state.engine()?.calendar_create(&calendar_id, &draft).await
}

#[tauri::command]
pub async fn calendar_update(
    uid: String,
    draft: EventDraftInput,
    state: State<'_, MailState>,
) -> MailResult<Value> {
    state.engine()?.calendar_update(&uid, &draft).await
}

#[tauri::command]
pub async fn calendar_delete(uid: String, state: State<'_, MailState>) -> MailResult<()> {
    state.engine()?.calendar_delete(&uid).await
}

/// Moves an instance to new wall-clock times in `tzid` (the event's own zone; `startUtc`/`endUtc`
/// are the same instants, used when the zone has no Windows name), keeping its calendar.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn calendar_move(
    uid: String,
    start: String,
    end: String,
    tzid: Option<String>,
    start_utc: Option<String>,
    end_utc: Option<String>,
    calendar_id: Option<String>,
    state: State<'_, MailState>,
) -> MailResult<Value> {
    let input = EventMoveInput {
        start,
        end,
        tzid,
        start_utc,
        end_utc,
        calendar_id: calendar_id.unwrap_or_default(),
    };
    state.engine()?.calendar_move(&uid, &input).await
}

#[tauri::command]
pub async fn calendar_respond(
    account_id: String,
    ical_uid: String,
    response: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state
        .engine()?
        .calendar_respond(&account_id, &ical_uid, &response)
        .await
}

#[cfg(test)]
mod tests {
    use tabellarius_mail::credentials::MemorySecretStore;
    use tabellarius_mail::{EngineConfig, UnprotectedDevKeyProtector};

    use super::*;
    use crate::store_lock;

    struct NoEvents;
    impl EngineEvents for NoEvents {
        fn sync_progress(&self, _: &[AccountSyncProgress]) {}
        fn mail_changed(&self) {}
    }

    fn engine(dir: &std::path::Path) -> Arc<Engine> {
        Engine::new(
            EngineConfig {
                data_dir: dir.to_path_buf(),
                graph_base: "http://127.0.0.1:9".into(),
                oauth: None,
                open_browser: Arc::new(|_: &str| Ok(())),
                broker: None,
                key_protector: Arc::new(UnprotectedDevKeyProtector),
            },
            Arc::new(MemorySecretStore::default()),
            Arc::new(NoEvents),
        )
        .unwrap()
    }

    fn code(state: &MailState) -> Option<&'static str> {
        match state.engine() {
            Ok(_) => None,
            Err(e) if e.code == codes::STARTING => Some(codes::STARTING),
            Err(e) if e.code == codes::UPDATING => Some(codes::UPDATING),
            Err(e) if e.code == codes::OPEN_FAILED => Some(codes::OPEN_FAILED),
            Err(_) => Some("other"),
        }
    }

    /// A fault while opening the store never leaves the UI on "starting": commands answer
    /// `tabMailOpenFailed`, and a retry can open it.
    #[test]
    fn a_panic_while_opening_is_a_failure_that_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let state = MailState::starting();
        let attempt = state.begin_open().unwrap();
        assert!(state.begin_open().is_none(), "one attempt at a time");
        let lock = store_lock::try_acquire(dir.path()).unwrap();
        assert!(state.open_with(lock, || panic!("broken store")).is_none());
        assert_eq!(code(&state), Some(codes::OPEN_FAILED));
        assert!(!state.open_timed_out(attempt), "already decided");

        let retry = state.begin_open().expect("a failed open can be retried");
        assert!(retry > attempt);
        assert_eq!(code(&state), Some(codes::STARTING));
        let engine = engine(dir.path());
        let lock = store_lock::try_acquire(dir.path()).unwrap();
        assert!(state.open_with(lock, || Ok(engine.clone())).is_some());
        assert_eq!(code(&state), None);
        assert!(state.begin_open().is_none(), "never while open");
        state.shutdown();
    }

    /// An open that does not answer within the deadline is reported; a late deadline of an
    /// earlier attempt changes nothing, and an open finishing late still takes over.
    #[test]
    fn an_open_past_its_deadline_is_reported_and_a_late_open_still_wins() {
        let dir = tempfile::tempdir().unwrap();
        let state = MailState::starting();
        let first = state.begin_open().unwrap();
        assert!(state.open_timed_out(first));
        assert_eq!(code(&state), Some(codes::OPEN_FAILED));
        assert!(
            state.begin_open().is_none(),
            "the slow attempt is still running"
        );
        let engine = engine(dir.path());
        let lock = store_lock::try_acquire(dir.path()).unwrap();
        state.open_with(lock, || Ok(engine.clone()));
        assert_eq!(code(&state), None, "the late open replaces the failure");
        assert!(!state.open_timed_out(first));
        assert_eq!(code(&state), None);

        // A thread that stopped outside `open_with` is a failure too (stale attempts ignored).
        let other = MailState::starting();
        let attempt = other.begin_open().unwrap();
        other.open_failed(attempt + 1);
        assert_eq!(code(&other), Some(codes::STARTING));
        other.open_failed(attempt);
        assert_eq!(code(&other), Some(codes::OPEN_FAILED));
        state.shutdown();
    }

    /// Opening, pausing and resuming happen on plain threads (the store-lock waiter, the
    /// update handoff): the engine's background work starts on the app runtime from there, and
    /// focus events reach the engine only while it is open.
    #[test]
    fn pause_and_resume_from_plain_threads() {
        let dir = tempfile::tempdir().unwrap();
        let state = MailState::starting();
        state.window_focused();
        assert_eq!(code(&state), Some(codes::STARTING));
        let engine = engine(dir.path());
        let lock = store_lock::try_acquire(dir.path()).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| state.opened(Ok(engine.clone()), lock));
        });
        assert_eq!(code(&state), None);

        for _ in 0..2 {
            std::thread::scope(|s| {
                s.spawn(|| state.pause());
            });
            assert_eq!(code(&state), Some(codes::UPDATING));
            state.window_focused();
            assert!(engine.watching().is_empty());
            std::thread::scope(|s| {
                s.spawn(|| state.resume());
            });
            assert_eq!(code(&state), None);
            state.window_focused();
        }
        state.shutdown();
    }
}
