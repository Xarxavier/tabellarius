//! Windows notifications ("toasts"), shared by the update notice and new-mail notifications.
//!
//! The app is unpackaged, so its notification id (the Tauri identifier) is registered for the
//! current user under `HKCU\Software\Classes\AppUserModelId\<id>` with a display name (as the
//! Windows App SDK does) before a notification is shown. Clicking a notification while the app
//! runs calls the given handler; the last few notifications are kept alive so their handlers
//! stay registered.

use tauri::{AppHandle, Manager};

/// Notifications kept alive for their click handlers.
#[cfg(windows)]
const KEEP: usize = 16;

pub fn xml_escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_owned(),
            '<' => "&lt;".to_owned(),
            '>' => "&gt;".to_owned(),
            '"' => "&quot;".to_owned(),
            '\'' => "&apos;".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// Brings the main window to the front.
pub fn bring_to_front(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The id is the fixed app identifier (letters, digits and dots).
fn valid_app_id(app_id: &str) -> bool {
    !app_id.is_empty()
        && app_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.')
}

/// Shows a notification (`xml`: a toast document; every text in it already escaped) and calls
/// `on_click` when it is clicked. Whether it was shown.
#[cfg(windows)]
pub fn show(
    _app: &AppHandle,
    app_id: &str,
    xml: &str,
    on_click: impl Fn() + Send + Sync + 'static,
) -> bool {
    if !valid_app_id(app_id) {
        return false;
    }
    let key = format!(r"HKCU\Software\Classes\AppUserModelId\{app_id}");
    crate::update::reg_set(&key, "DisplayName", "REG_SZ", "Tabellarius");
    native::show(app_id, xml, on_click).is_ok()
}

#[cfg(not(windows))]
pub fn show(
    app: &AppHandle,
    app_id: &str,
    xml: &str,
    on_click: impl Fn() + Send + Sync + 'static,
) -> bool {
    let _ = (app, valid_app_id(app_id), xml, on_click);
    false
}

#[cfg(windows)]
mod native {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::{HSTRING, IInspectable};

    static SHOWN: Mutex<VecDeque<ToastNotification>> = Mutex::new(VecDeque::new());

    pub fn show(
        app_id: &str,
        xml: &str,
        on_click: impl Fn() + Send + Sync + 'static,
    ) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                on_click();
                Ok(())
            },
        ))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?
            .Show(&toast)?;
        let mut shown = SHOWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shown.push_back(toast);
        while shown.len() > super::KEEP {
            shown.pop_front();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml_and_accepts_only_plain_app_ids() {
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
        assert!(valid_app_id("org.tabellarius.desktop"));
        for bad in ["", "org\\tabellarius", "a b", "x;y"] {
            assert!(!valid_app_id(bad), "{bad}");
        }
    }
}
