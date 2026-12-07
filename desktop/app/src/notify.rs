//! Native desktop notifications for Linux (`notify-send` / `gdbus`) and
//! Windows (WinRT `ToastNotificationManager`).
//!
//! Spawns asynchronously without blocking the UI or engine thread, and silently
//! no-ops in headless environments or CI.

/// Sends a best-effort desktop notification.
pub fn send_notification(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && std::env::var_os("DISPLAY").is_none()
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
        {
            return;
        }
        let title = title.to_owned();
        let body = body.to_owned();
        let _ = std::thread::Builder::new()
            .name("cpx-notify".to_owned())
            .spawn(move || {
                let via_notify_send = std::process::Command::new("notify-send")
                    .args(["--app-name=CPX Call", "--icon=audio-headset", &title, &body])
                    .status()
                    .is_ok_and(|s| s.success());
                if !via_notify_send {
                    let _ = std::process::Command::new("gdbus")
                        .args([
                            "call",
                            "--session",
                            "--dest",
                            "org.freedesktop.Notifications",
                            "--object-path",
                            "/org/freedesktop/Notifications",
                            "--method",
                            "org.freedesktop.Notifications.Notify",
                            "CPX Call",
                            "0",
                            "audio-headset",
                            &title,
                            &body,
                            "[]",
                            "{}",
                            "4000",
                        ])
                        .output();
                }
            });
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        if std::env::var_os("CI").is_some() {
            return;
        }
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let xml_title = escape_xml(title);
        let xml_body = escape_xml(body);
        let _ = std::thread::Builder::new()
            .name("cpx-notify-win".to_owned())
            .spawn(move || {
                let script = format!(
                    "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
                     [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] > $null; \
                     $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
                     $xml.LoadXml('<toast><visual><binding template=\"ToastGeneric\"><text>{xml_title}</text><text>{xml_body}</text></binding></visual></toast>'); \
                     $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
                     [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('CPX Call').Show($toast)"
                );
                let _ = std::process::Command::new("powershell")
                    .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            });
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (title, body);
    }
}

#[allow(dead_code)]
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' | '\n' => out.push(' '),
            c if !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape_xml;

    #[test]
    fn escapes_xml_and_strips_control_chars() {
        assert_eq!(
            escape_xml("Oi <Lucas> & 'amigos'\n\"call\""),
            "Oi &lt;Lucas&gt; &amp; &apos;amigos&apos; &quot;call&quot;"
        );
    }
}
