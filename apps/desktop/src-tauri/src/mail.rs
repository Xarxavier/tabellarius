//! Tauri commands and events over the mail engine (`tabellarius-mail`). Contract: "Mail engine"
//! in docs/ARCHITECTURE.md. Errors reach the UI as `{ code, message }`.

use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;
use tabellarius_mail::calendar::EventDraftInput;
use tabellarius_mail::model::{
    AccountDto, AccountSyncProgress, DraftInput, FolderDto, FolderKey, ImapAccountInput,
    MessageBodyDto, MessageDto, TrustedSenderDto,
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
}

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
pub struct MailState(RwLock<Slot>);

impl MailState {
    /// Waiting for the store lock.
    pub fn starting() -> Self {
        Self(RwLock::new(Slot::Starting))
    }

    fn slot(&self) -> std::sync::RwLockWriteGuard<'_, Slot> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The engine opened (or failed to open) under `lock`.
    pub fn opened(&self, engine: MailResult<Arc<Engine>>, lock: StoreLock) {
        *self.slot() = match engine {
            Ok(engine) => Slot::Open {
                engine,
                _lock: lock,
            },
            Err(error) => Slot::Failed(error),
        };
    }

    /// The store lock could not be taken: this copy never opens the store.
    pub fn store_in_use(&self) {
        *self.slot() = Slot::Failed(MailError::new(
            codes::STORE_IN_USE,
            "Another Tabellarius window is using your mail. Close it, then start Tabellarius again.",
        ));
    }

    fn engine(&self) -> MailResult<Arc<Engine>> {
        match &*self.0.read().unwrap_or_else(PoisonError::into_inner) {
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
                tauri::async_runtime::spawn({
                    let engine = engine.clone();
                    async move { engine.start_watchers() }
                });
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
}

fn folder(key: &str) -> MailResult<FolderKey> {
    FolderKey::parse(key).ok_or_else(|| MailError::invalid("Unknown folder."))
}

#[tauri::command]
pub fn mail_capabilities(state: State<'_, MailState>) -> MailResult<CapabilitiesDto> {
    Ok(state.engine()?.capabilities())
}

#[tauri::command]
pub fn mail_accounts(state: State<'_, MailState>) -> MailResult<Vec<AccountDto>> {
    Ok(state.engine()?.accounts())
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
pub fn mail_folders(state: State<'_, MailState>) -> MailResult<Vec<FolderDto>> {
    state.engine()?.folders()
}

/// Syncs one custom folder now (opening it, or a manual sync while it is open).
#[tauri::command]
pub async fn mail_sync_folder(key: String, state: State<'_, MailState>) -> MailResult<SyncOutcome> {
    state.engine()?.sync_folder(folder(&key)?).await
}

#[tauri::command]
pub fn mail_messages(state: State<'_, MailState>) -> MailResult<Vec<MessageDto>> {
    state.engine()?.messages()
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
pub fn mail_trust_sender(
    account_id: String,
    address: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.trust_sender(&account_id, &address)
}

#[tauri::command]
pub fn mail_untrust_sender(
    account_id: String,
    address: String,
    state: State<'_, MailState>,
) -> MailResult<()> {
    state.engine()?.untrust_sender(&account_id, &address)
}

#[tauri::command]
pub fn mail_trusted_senders(state: State<'_, MailState>) -> MailResult<Vec<TrustedSenderDto>> {
    state.engine()?.trusted_senders()
}

#[tauri::command]
pub fn mail_save_draft(draft: DraftInput, state: State<'_, MailState>) -> MailResult<MessageDto> {
    state.engine()?.save_draft(&draft)
}

#[tauri::command]
pub fn mail_discard_draft(id: String, state: State<'_, MailState>) -> MailResult<()> {
    state.engine()?.discard_draft(&id)
}

#[tauri::command]
pub async fn mail_send(draft: DraftInput, state: State<'_, MailState>) -> MailResult<MessageDto> {
    state.engine()?.send(&draft).await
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

/// Moves an instance to new wall-clock times (in `tzid`, UTC when absent).
#[tauri::command]
pub async fn calendar_move(
    uid: String,
    start: String,
    end: String,
    tzid: Option<String>,
    calendar_id: Option<String>,
    state: State<'_, MailState>,
) -> MailResult<Value> {
    state
        .engine()?
        .calendar_move(
            &uid,
            &start,
            &end,
            tzid.as_deref(),
            calendar_id.as_deref().unwrap_or(""),
        )
        .await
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
