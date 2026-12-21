//! Windows toasts under Feresa's own app id, so they carry its name and stay in the notification
//! list.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tauri_winrt_notification::Toast;

pub const TOAST_EVENT: &str = "feresa://toast";

#[derive(Debug, Clone, Deserialize)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub thread_id: String,
    pub kind: String,
    pub item_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct Activated {
    thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    item_id: Option<String>,
    action: &'static str,
}

pub fn app_id(dev: bool) -> &'static str {
    if dev {
        "dev.feresa.desktop"
    } else {
        "app.feresa.desktop"
    }
}

/// Windows shows a toast under the name registered for its app id, and finds the id of a
/// window's process through the explicit id set here.
pub fn register_app_id(app_id: &str, display_name: &str) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

    let id = wide(app_id);
    let key = wide(&format!(r"Software\Classes\AppUserModelId\{app_id}"));
    let value = wide("DisplayName");
    let name = wide(display_name);
    // SAFETY: every pointer is to a NUL-terminated UTF-16 buffer that outlives the call, and the
    // byte count covers exactly the name buffer.
    unsafe {
        if SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) < 0 {
            eprintln!("cannot set the app id {app_id}");
        }
        let status = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            name.as_ptr().cast(),
            (name.len() * 2) as u32,
        );
        if status != 0 {
            eprintln!("cannot register the app id {app_id}: error {status}");
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A click on the toast's body arrives without arguments; a button's arrives with its action.
fn action_of(arguments: Option<&str>) -> &'static str {
    match arguments {
        Some("allow") => "allow",
        Some("deny") => "deny",
        _ => "open",
    }
}

pub fn show(app: &AppHandle, app_id: &str, notification: Notification) -> Result<(), String> {
    let mut toast = Toast::new(app_id)
        .title(&notification.title)
        .text1(&notification.body);
    if notification.kind == "approval" && notification.item_id.is_some() {
        toast = toast
            .add_button("Allow", "allow")
            .add_button("Deny", "deny");
    }
    let app = app.clone();
    let Notification {
        thread_id, item_id, ..
    } = notification;
    toast
        .on_activated(move |arguments| {
            let action = action_of(arguments.as_deref());
            if action == "open" {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Some(window) = handle.get_webview_window("main") {
                        crate::reveal(&window);
                    }
                });
            }
            let activated = Activated {
                thread_id: thread_id.clone(),
                item_id: item_id.clone(),
                action,
            };
            if let Err(err) = app.emit(TOAST_EVENT, activated) {
                eprintln!("cannot tell the page about a toast: {err}");
            }
            Ok(())
        })
        .show()
        .map_err(|err| format!("The notification could not be shown: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_answers_and_the_body_opens() {
        assert_eq!(action_of(Some("allow")), "allow");
        assert_eq!(action_of(Some("deny")), "deny");
        assert_eq!(action_of(None), "open");
        assert_eq!(action_of(Some("something else")), "open");
    }
}
