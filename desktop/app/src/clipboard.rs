//! Lightweight clipboard copy helper (zero external crates).
//!
//! On Linux tries `wl-copy` (Wayland), then `xclip`, then `xsel`.
//! On Windows pipes UTF-8 text to `clip.exe`.

use std::io::Write;
use std::process::{Command, Stdio};

/// Copies `text` to the OS clipboard. Returns `true` if a clipboard tool succeeded.
pub fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let candidates: &[(&str, &[&str])] = if crate::wayland_portal::is_wayland_session() {
            &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        } else {
            &[
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
                ("wl-copy", &[]),
            ]
        };
        for &(bin, args) in candidates {
            if pipe_to_command(bin, args, text) {
                return true;
            }
        }
        false
    }
    #[cfg(windows)]
    {
        pipe_to_command("clip", &[], text)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = text;
        false
    }
}

fn pipe_to_command(bin: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    child.wait().is_ok_and(|s| s.success())
}
