//! Windows notifications for the page. Inside the WebView the browser's
//! `Notification` is always denied, so the page asks the app instead: someone
//! started sharing, wrote in the chat, sent a direct message, joined the room.
//! The page decides when (only while you are not looking at the app).

use tauri::{AppHandle, Runtime};
use tauri_plugin_notification::NotificationExt;

const TITLE_MAX: usize = 80;
const BODY_MAX: usize = 200;

#[tauri::command]
pub fn notify<R: Runtime>(app: AppHandle<R>, title: String, body: String) -> Result<(), String> {
    app.notification()
        .builder()
        .title(clip(&title, TITLE_MAX))
        .body(clip(&body, BODY_MAX))
        .show()
        .map_err(|e| e.to_string())
}

/// At most `max` characters, without control characters (one line each).
fn clip(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::clip;

    #[test]
    fn keeps_notifications_short_and_on_one_line() {
        assert_eq!(clip("Ana\nentrou", 80), "Ana entrou");
        assert_eq!(clip("ééééé", 3), "ééé");
    }
}
