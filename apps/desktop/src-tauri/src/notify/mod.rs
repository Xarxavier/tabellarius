//! Windows notifications for new mail (see "New-mail notifications" in docs/ARCHITECTURE.md).
//!
//! The mail engine reports new arrivals in an account's inbox after a background sync
//! (`EngineEvents::new_mail`); [`policy`] decides what to show, the Windows notification
//! mechanism the updater uses (`crate::toast`) shows it, and clicking it brings the window to the
//! front and opens the message (`mail://open-message`) or, for a summary, the account's inbox
//! (`mail://open-inbox`). Settings ("Do not disturb", per-account switches) live in
//! `notifications.json` ([`settings`]).

pub mod policy;
pub mod settings;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tabellarius_mail::model::NewMessage;
use tauri::{AppHandle, Emitter, State};

pub use policy::{Context, Toast, plan, sanitize};
pub use settings::NotifySettings;

/// Clicking a message notification: `{ accountId, messageId }`.
pub const EVENT_OPEN_MESSAGE: &str = "mail://open-message";
/// Clicking a summary notification: `{ accountId }`.
pub const EVENT_OPEN_INBOX: &str = "mail://open-inbox";
/// Most inboxes the UI can report as on screen.
const MAX_WATCHED: usize = 64;

/// Shows one notification (Windows in the app, a recorder in tests).
pub trait Toaster: Send + Sync + 'static {
    /// Whether it was shown.
    fn show(&self, toast: &Toast) -> bool;
}

/// What the UI shows, as far as notifications care.
#[derive(Default)]
struct View {
    focused: bool,
    inboxes: HashSet<String>,
    spanish: bool,
}

/// Managed state: the settings and what the window shows.
pub struct NotifyCenter {
    data_dir: PathBuf,
    settings: Mutex<NotifySettings>,
    view: Mutex<View>,
    toaster: Arc<dyn Toaster>,
}

/// `notifications_settings` and the setters' answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDto {
    pub do_not_disturb: bool,
    pub muted_accounts: Vec<String>,
}

impl NotifyCenter {
    /// Loads the settings; notification text starts in the OS language until the UI reports its
    /// own. `focused` is the window's focus at start-up: Windows sends no focus event for the
    /// state the window starts in.
    pub fn new(data_dir: PathBuf, toaster: Arc<dyn Toaster>, spanish: bool, focused: bool) -> Self {
        let settings = NotifySettings::load(&data_dir);
        Self {
            data_dir,
            settings: Mutex::new(settings),
            view: Mutex::new(View {
                spanish,
                focused,
                ..View::default()
            }),
            toaster,
        }
    }

    fn settings(&self) -> std::sync::MutexGuard<'_, NotifySettings> {
        self.settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn view(&self) -> std::sync::MutexGuard<'_, View> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn dto(&self) -> SettingsDto {
        let settings = self.settings();
        SettingsDto {
            do_not_disturb: settings.do_not_disturb,
            muted_accounts: settings.muted_accounts.clone(),
        }
    }

    fn save(&self, settings: &NotifySettings) {
        if settings.save(&self.data_dir).is_err() {
            tracing::info!(
                code = "tabNotifySettingsNotSaved",
                "notification settings not saved"
            );
        }
    }

    pub fn set_do_not_disturb(&self, on: bool) -> SettingsDto {
        {
            let mut settings = self.settings();
            settings.do_not_disturb = on;
            self.save(&settings);
        }
        self.dto()
    }

    pub fn set_account(&self, account: &str, enabled: bool) -> SettingsDto {
        {
            let mut settings = self.settings();
            if settings.set_account(account, enabled) {
                self.save(&settings);
            }
        }
        self.dto()
    }

    /// The main window gained or lost the focus.
    pub fn set_focused(&self, focused: bool) {
        self.view().focused = focused;
    }

    /// The UI reports which accounts' inboxes are on screen and its language.
    pub fn set_view(&self, inboxes: &[String], spanish: bool) {
        let mut view = self.view();
        view.inboxes = inboxes
            .iter()
            .filter(|id| settings::valid_account_id(id))
            .take(MAX_WATCHED)
            .cloned()
            .collect();
        view.spanish = spanish;
    }

    /// New mail arrived: shows what the policy allows. Returns how many notifications were shown.
    pub fn new_mail(&self, arrivals: &[NewMessage]) -> usize {
        if arrivals.is_empty() {
            return 0;
        }
        let toasts = {
            let settings = self.settings();
            let view = self.view();
            let none = HashSet::new();
            plan(
                arrivals,
                &Context {
                    settings: &settings,
                    watched_inboxes: if view.focused { &view.inboxes } else { &none },
                    spanish: view.spanish,
                },
            )
        };
        let shown = toasts.iter().filter(|t| self.toaster.show(t)).count();
        if shown < toasts.len() {
            tracing::info!(code = "tabNotifyFailed", "new-mail notification not shown");
        }
        shown
    }
}

/// The notification XML (ToastGeneric: title, body, attribution).
pub fn toast_xml(toast: &Toast) -> String {
    let (title, body, attribution) = match toast {
        Toast::Message {
            title,
            body,
            attribution,
            ..
        }
        | Toast::Summary {
            title,
            body,
            attribution,
            ..
        } => (title, body, attribution),
    };
    let attribution = if attribution.is_empty() {
        String::new()
    } else {
        format!(
            "<text placement=\"attribution\">{}</text>",
            crate::toast::xml_escape(attribution)
        )
    };
    format!(
        "<toast launch=\"mail\"><visual><binding template=\"ToastGeneric\"><text hint-maxLines=\"1\">{}</text><text hint-maxLines=\"2\">{}</text>{attribution}</binding></visual></toast>",
        crate::toast::xml_escape(title),
        crate::toast::xml_escape(body),
    )
}

/// Shows notifications with the Windows mechanism shared with the updater.
pub struct WindowsToaster {
    pub app: AppHandle,
    pub app_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenMessage {
    account_id: String,
    message_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenInbox {
    account_id: String,
}

impl Toaster for WindowsToaster {
    fn show(&self, toast: &Toast) -> bool {
        let app = self.app.clone();
        let toast_owned = toast.clone();
        crate::toast::show(&self.app, &self.app_id, &toast_xml(toast), move || {
            crate::toast::bring_to_front(&app);
            let _ = match &toast_owned {
                Toast::Message {
                    account_id,
                    message_id,
                    ..
                } => app.emit(
                    EVENT_OPEN_MESSAGE,
                    OpenMessage {
                        account_id: account_id.clone(),
                        message_id: message_id.clone(),
                    },
                ),
                Toast::Summary { account_id, .. } => app.emit(
                    EVENT_OPEN_INBOX,
                    OpenInbox {
                        account_id: account_id.clone(),
                    },
                ),
            };
        })
    }
}

/// `notifications_settings`.
#[tauri::command]
pub fn notifications_settings(center: State<'_, NotifyCenter>) -> SettingsDto {
    center.dto()
}

/// `notifications_set_do_not_disturb`.
#[tauri::command]
pub fn notifications_set_do_not_disturb(
    enabled: bool,
    center: State<'_, NotifyCenter>,
) -> SettingsDto {
    center.set_do_not_disturb(enabled)
}

/// `notifications_set_account`: one account's switch (ids that are not acceptable are ignored).
#[tauri::command]
pub fn notifications_set_account(
    account_id: String,
    enabled: bool,
    center: State<'_, NotifyCenter>,
) -> SettingsDto {
    center.set_account(&account_id, enabled)
}

/// `notifications_view`: the inboxes on screen (`inboxes`: account ids) and the UI language.
#[tauri::command]
pub fn notifications_view(inboxes: Vec<String>, language: String, center: State<'_, NotifyCenter>) {
    center.set_view(&inboxes, language.eq_ignore_ascii_case("es"));
}

#[cfg(test)]
mod tests {
    use tabellarius_mail::model::Screening;

    use super::*;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Toast>>);

    impl Toaster for Recorder {
        fn show(&self, toast: &Toast) -> bool {
            self.0.lock().unwrap().push(toast.clone());
            true
        }
    }

    fn arrival(id: &str, account: &str) -> NewMessage {
        NewMessage {
            id: id.into(),
            account_id: account.into(),
            account_label: "Work".into(),
            from_name: "Ana".into(),
            from_email: "ana@example.org".into(),
            subject: "Hello".into(),
            screening: Screening::Clean,
        }
    }

    fn center() -> (tempfile::TempDir, Arc<Recorder>, NotifyCenter) {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Arc::new(Recorder::default());
        let center = NotifyCenter::new(dir.path().to_owned(), recorder.clone(), false, false);
        (dir, recorder, center)
    }

    #[test]
    fn the_watched_inbox_is_quiet_only_while_the_window_is_focused() {
        let (_dir, recorder, center) = center();
        center.set_view(&["a1".to_owned()], false);
        center.set_focused(true);
        assert_eq!(center.new_mail(&[arrival("1", "a1")]), 0);
        assert_eq!(center.new_mail(&[arrival("2", "a2")]), 1, "another account");
        center.set_focused(false);
        assert_eq!(center.new_mail(&[arrival("3", "a1")]), 1);
        assert_eq!(recorder.0.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_window_focused_at_start_up_keeps_its_inbox_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Arc::new(Recorder::default());
        let center = NotifyCenter::new(dir.path().to_owned(), recorder.clone(), false, true);
        center.set_view(&["a1".to_owned()], false);
        assert_eq!(center.new_mail(&[arrival("1", "a1")]), 0);
        center.set_focused(false);
        assert_eq!(center.new_mail(&[arrival("2", "a1")]), 1);
    }

    #[test]
    fn a_large_batch_after_a_restart_is_one_summary() {
        let (dir, _recorder, center) = center();
        center.set_do_not_disturb(false);
        drop(center);
        let recorder = Arc::new(Recorder::default());
        let restarted = NotifyCenter::new(dir.path().to_owned(), recorder.clone(), false, false);
        let batch: Vec<NewMessage> = (0..50).map(|i| arrival(&i.to_string(), "a1")).collect();
        assert_eq!(restarted.new_mail(&batch), 1);
        let shown = recorder.0.lock().unwrap();
        assert_eq!(shown.len(), 1);
        assert!(
            matches!(&shown[0], Toast::Summary { account_id, .. } if account_id == "a1"),
            "{:?}",
            shown[0]
        );
    }

    #[test]
    fn settings_apply_at_once_and_survive_a_restart() {
        let (dir, recorder, center) = center();
        center.set_account("a1", false);
        assert_eq!(center.new_mail(&[arrival("1", "a1")]), 0);
        let dto = center.set_do_not_disturb(true);
        assert_eq!(
            dto,
            SettingsDto {
                do_not_disturb: true,
                muted_accounts: vec!["a1".into()],
            }
        );
        assert_eq!(center.new_mail(&[arrival("2", "a2")]), 0);
        assert!(recorder.0.lock().unwrap().is_empty());

        let restarted = NotifyCenter::new(dir.path().to_owned(), recorder.clone(), false, false);
        assert_eq!(restarted.dto(), dto);
        restarted.set_do_not_disturb(false);
        assert_eq!(restarted.new_mail(&[arrival("3", "a2")]), 1);
    }

    #[test]
    fn the_ui_language_is_used_for_the_text() {
        let (_dir, recorder, center) = center();
        center.set_view(&[], true);
        let mut m = arrival("1", "a1");
        m.screening = Screening::Suspicious;
        center.new_mail(&[m]);
        assert!(matches!(
            &recorder.0.lock().unwrap()[0],
            Toast::Message { title, .. } if title == "Mensaje nuevo marcado como sospechoso"
        ));
    }

    #[test]
    fn the_notification_xml_escapes_everything_shown() {
        let xml = toast_xml(&Toast::Message {
            account_id: "a1".into(),
            message_id: "1".into(),
            title: "Ana <ana@example.org>".into(),
            body: "Q&A \"today\"".into(),
            attribution: "Work".into(),
        });
        assert!(xml.contains("<text hint-maxLines=\"1\">Ana &lt;ana@example.org&gt;</text>"));
        assert!(xml.contains("Q&amp;A &quot;today&quot;"));
        assert!(xml.contains("<text placement=\"attribution\">Work</text>"));
    }
}
