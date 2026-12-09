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

/// Reads a PNG image from the OS clipboard (used to paste screenshots into group chat).
pub fn read_clipboard_image_png() -> Option<Vec<u8>> {
    #[cfg(target_os = "linux")]
    {
        let candidates: &[(&str, &[&str])] = if crate::wayland_portal::is_wayland_session() {
            &[
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
                (
                    "xclip",
                    &["-selection", "clipboard", "-t", "image/png", "-o"],
                ),
            ]
        } else {
            &[
                (
                    "xclip",
                    &["-selection", "clipboard", "-t", "image/png", "-o"],
                ),
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
            ]
        };
        for &(bin, args) in candidates {
            if let Ok(out) = Command::new(bin).args(args).output() {
                if out.status.success() && out.stdout.len() > 32 {
                    return Some(out.stdout);
                }
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let tmp = std::env::temp_dir().join(format!("cpx-clip-{}.png", std::process::id()));
        let tmp_str = tmp.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             if ([System.Windows.Forms.Clipboard]::ContainsImage()) {{ \
               $img = [System.Windows.Forms.Clipboard]::GetImage(); \
               $img.Save('{tmp_str}', [System.Drawing.Imaging.ImageFormat]::Png); \
               $img.Dispose(); \
             }}"
        );
        let status = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        if !status.success() {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        let data = std::fs::read(&tmp).ok();
        let _ = std::fs::remove_file(&tmp);
        data.filter(|b| b.len() > 32)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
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
