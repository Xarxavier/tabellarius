//! Tauri commands and events over the mail engine (`tabellarius-mail`). Contract: "Mail engine"
//! in docs/ARCHITECTURE.md. Errors reach the UI as `{ code, message }`.

use std::sync::Arc;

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

pub const EVENT_SYNC_PROGRESS: &str = "mail://sync-progress";
pub const EVENT_MAIL_CHANGED: &str = "mail://changed";
pub const EVENT_CALENDAR_CHANGED: &str = "calendar://changed";
/// Windows could not sign in the account; the sign-in continues in the browser.
pub const EVENT_SIGN_IN_FALLBACK: &str = "mail://sign-in-fallback";

/// The engine, once it could be opened (a broken cache or credential store leaves `None` and
/// every command answers the error).
pub struct MailState(pub Result<Arc<Engine>, MailError>);

impl MailState {
    fn engine(&self) -> MailResult<Arc<Engine>> {
        self.0.clone()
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
