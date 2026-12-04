//! Native desktop notifications for Linux (`notify-send` / `gdbus` fallback).
//!
//! Spawns asynchronously without blocking the UI or engine thread, and silently
//! no-ops in headless environments or non-Linux builds.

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
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (title, body);
    }
}
