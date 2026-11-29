//! "Abrir com o Windows": a value in the user's Run key (no administrator
//! needed, like any per-user app). The app then starts with `--bandeja` and
//! stays next to the clock until it is clicked.

/// The command-line flag for starting hidden next to the clock.
pub const HIDDEN_FLAG: &str = "--bandeja";

/// Whether the app opens with Windows.
#[tauri::command]
pub fn autostart_status() -> Result<bool, String> {
    imp::enabled()
}

/// Turns opening with Windows on or off; returns the new state.
#[tauri::command]
pub fn set_autostart(on: bool) -> Result<bool, String> {
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        imp::enable(&command_line(&exe.to_string_lossy()))?;
    } else {
        imp::disable()?;
    }
    imp::enabled()
}

/// What the Run key starts: the app, quoted (the path may have spaces), hidden.
fn command_line(exe: &str) -> String {
    format!("\"{exe}\" {HIDDEN_FLAG}")
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "CPX Call";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn enabled() -> Result<bool, String> {
        let (key, value) = (wide(RUN_KEY), wide(VALUE));
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        match status {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => Err(format!("não deu para ler o registro ({other})")),
        }
    }

    pub fn enable(command: &str) -> Result<(), String> {
        let (key, value, data) = (wide(RUN_KEY), wide(VALUE), wide(command));
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("não deu para gravar no registro ({status})"))
        }
    }

    pub fn disable() -> Result<(), String> {
        let (key, value) = (wide(RUN_KEY), wide(VALUE));
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("não deu para apagar do registro ({status})"))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn enabled() -> Result<bool, String> {
        Ok(false)
    }
    pub fn enable(_command: &str) -> Result<(), String> {
        Err("abrir com o sistema só existe no Windows".to_owned())
    }
    pub fn disable() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::command_line;

    #[test]
    fn quotes_the_path_and_starts_hidden() {
        assert_eq!(
            command_line(r"C:\Users\Ana Paula\AppData\Local\CPX Call\cpx-call-desktop.exe"),
            r#""C:\Users\Ana Paula\AppData\Local\CPX Call\cpx-call-desktop.exe" --bandeja"#
        );
    }
}
