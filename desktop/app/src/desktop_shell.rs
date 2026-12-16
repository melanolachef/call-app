//! Windows desktop shell integration for the native `cpx-app`:
//! - Single-instance enforcement (`CreateMutexW` + `WM_COPYDATA` handoff)
//! - `cpxcall://` URL protocol registration (`HKCU\Software\Classes\cpxcall`)
//! - Native Windows System Tray icon & context menu (`Shell_NotifyIconW`)
//!
//! Pure-Rust deep-link parsing runs and is tested on every OS; Win32 tray and
//! registry integration activate automatically on `#[cfg(windows)]`.

/// Events delivered from the system tray icon or a secondary instance launch.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TrayEvent {
    ShowWindow,
    ToggleMute,
    LeaveRoom,
    OpenDeepLink(String),
    Quit,
}

/// Parses a `cpxcall://` deep link or CPX Call invite/room URL passed via CLI
/// or OS protocol activation into a clean target string for `AppCommand::JoinInvite`.
pub fn parse_cpx_deep_link(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return None;
    }

    // Group invite query (`?convite=XXXX`) in either https:// or cpxcall:// URLs.
    if let Some(pos) = trimmed.find("convite=") {
        let rest = &trimmed[pos + "convite=".len()..];
        let code: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if code.len() >= 4 {
            return Some(format!("?convite={code}"));
        }
    }

    // Custom scheme: `cpxcall://room/<id>`, `cpxcall://invite/<code>`, `cpxcall://<id>`
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("cpxcall://") {
        let rest = trimmed["cpxcall://".len()..].trim_matches('/');
        if let Some(after_invite) = rest
            .strip_prefix("invite/")
            .or_else(|| rest.strip_prefix("convite/"))
        {
            let code: String = after_invite
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if code.len() >= 4 {
                return Some(format!("?convite={code}"));
            }
        }
        let room_part = rest
            .strip_prefix("room/")
            .or_else(|| rest.strip_prefix("sala/"))
            .unwrap_or(rest);
        let clean: String = room_part
            .split(['?', '#', '/'])
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(64)
            .collect();
        if !clean.is_empty() {
            return Some(clean);
        }
        return None;
    }

    // Standard web room link: `https://.../room/<id>`
    if let Some(pos) = trimmed.find("/room/") {
        let rest = &trimmed[pos + "/room/".len()..];
        let clean: String = rest
            .split(['?', '#', '/'])
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(64)
            .collect();
        if !clean.is_empty() {
            return Some(clean);
        }
    }

    None
}

/// Command-line flag used when Windows starts the app at login so it stays
/// hidden next to the clock until clicked (matches `desktop/src/autostart.rs`).
pub const HIDDEN_FLAG: &str = "--bandeja";

/// Returns true when launched with `--bandeja` (e.g. from Windows autostart).
pub fn launched_hidden() -> bool {
    std::env::args().skip(1).any(|arg| arg == HIDDEN_FLAG)
}

/// Compares a GitHub release tag (e.g. `app-v0.8.0` or `v0.8.0`) against the
/// running version (`env!("CARGO_PKG_VERSION")`), returning `Some("0.8.0")`
/// when the remote version is strictly newer.
pub fn newer_release_version(tag: &str, current: &str) -> Option<String> {
    let clean = |s: &str| {
        s.trim()
            .trim_start_matches("app-v")
            .trim_start_matches("nativo-v")
            .trim_start_matches('v')
            .to_owned()
    };
    let parse_triple = |s: &str| -> Option<(u32, u32, u32)> {
        let mut parts = s.split(['.', '-', '+']);
        let maj = parts.next()?.parse().ok()?;
        let min = parts.next().unwrap_or("0").parse().ok()?;
        let pat = parts.next().unwrap_or("0").parse().ok()?;
        Some((maj, min, pat))
    };
    let remote = clean(tag);
    let local = clean(current);
    let r = parse_triple(&remote)?;
    let l = parse_triple(&local)?;
    (r > l).then_some(remote)
}

/// Checks GitHub Releases in the background for a newer app version.
pub fn check_for_updates(current_version: &str) -> Option<(String, String)> {
    let api = cpx_core::ApiClient::new("https://api.github.com", "");
    let v: serde_json::Value = api
        .get_json("/repos/melanolachef/call-app/releases/latest")
        .ok()?;
    let tag = v.get("tag_name").and_then(|t| t.as_str())?;
    let version = newer_release_version(tag, current_version)?;
    let url = v
        .get("html_url")
        .and_then(|u| u.as_str())
        .filter(|u| u.starts_with("https://github.com/"))
        .unwrap_or("https://github.com/melanolachef/call-app/releases/latest")
        .to_owned();
    Some((version, url))
}

/// Scans command-line arguments for a `cpxcall://` or CPX Call room/invite link.
pub fn extract_cli_deep_link() -> Option<String> {
    std::env::args()
        .skip(1)
        .filter(|arg| arg != HIDDEN_FLAG)
        .find_map(|arg| parse_cpx_deep_link(&arg))
}

/// Registers `cpxcall://` under `HKCU\Software\Classes\cpxcall` on Windows so
/// clicking app links in browsers opens directly in `cpx-app.exe`.
pub fn register_deep_link_protocol() {
    #[cfg(windows)]
    win::register_protocol();
}

/// Enables the dark native Win32 titlebar (`DWMWA_USE_IMMERSIVE_DARK_MODE`) on
/// Windows 10/11 so the window frame matches CPX Call's dark UI. No-op elsewhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn apply_dark_titlebar() {
    #[cfg(windows)]
    win::apply_dark_titlebar();
}

/// Enables or disables starting `cpx-app` automatically on OS login.
/// - Windows: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\CPXCall`
/// - Linux: `$XDG_CONFIG_HOME/autostart/cpx-call.desktop`
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_autostart(enabled)
    }
    #[cfg(target_os = "linux")]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
            })
            .ok_or_else(|| "não foi possível localizar ~/.config".to_owned())?;
        let dir = base.join("autostart");
        let file = dir.join("cpx-call.desktop");
        if !enabled {
            let _ = std::fs::remove_file(&file);
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("erro criando autostart: {e}"))?;
        let exe = std::env::current_exe().map_err(|e| format!("executável atual: {e}"))?;
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=CPX Call\nComment=Voz, chat e tela em Rust\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        std::fs::write(&file, desktop).map_err(|e| format!("erro salvando autostart: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = enabled;
        Err("abrir com o sistema não suportado nesta plataforma".to_owned())
    }
}

/// Keeps the single-instance OS mutex alive while `cpx-app` is running.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: *mut std::ffi::c_void,
}

impl SingleInstanceGuard {
    /// Acquires the single-instance lock. If another instance of `cpx-app` is
    /// already running on Windows, forwards `deep_link` (if any) via
    /// `WM_COPYDATA` to focus/navigate the running window and returns `None`.
    pub fn acquire_or_forward(deep_link: Option<&str>) -> Option<Self> {
        #[cfg(windows)]
        {
            win::acquire_or_forward(deep_link).map(|handle| Self { handle })
        }
        #[cfg(not(windows))]
        {
            let _ = deep_link;
            Some(Self {})
        }
    }
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            win::close_handle(self.handle);
        }
    }
}

/// Running background system-tray & IPC service. Dropping removes the tray icon.
pub struct TrayService {
    #[cfg(windows)]
    inner: Option<win::WinTray>,
}

impl TrayService {
    pub fn start(on_event: impl Fn(TrayEvent) + Send + Sync + 'static) -> Self {
        #[cfg(windows)]
        {
            if std::env::var_os("CI").is_some() {
                let _ = on_event;
                return Self { inner: None };
            }
            Self {
                inner: win::WinTray::start(on_event),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = on_event;
            Self {}
        }
    }

    pub fn set_tooltip(&self, text: &str) {
        #[cfg(windows)]
        if let Some(t) = self.inner.as_ref() {
            t.set_tooltip(text);
        }
        #[cfg(not(windows))]
        let _ = text;
    }
}

#[cfg(windows)]
mod win {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage,
        PostThreadMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, TrackPopupMenu,
        TranslateMessage, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_COPYDATA, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
        WM_QUIT, WM_RBUTTONUP, WNDCLASSW,
    };

    use super::{parse_cpx_deep_link, TrayEvent};

    const MUTEX_NAME: &str = "Local\\CPXCallNativeSingleInstance";
    const TRAY_CLASS: &str = "CPXCallNativeTrayWnd";
    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const TRAY_ICON_ID: u32 = 1;
    const COPYDATA_MAGIC: usize = 0x4350_5843; // "CPXC"

    const CMD_SHOW: usize = 1001;
    const CMD_MUTE: usize = 1002;
    const CMD_LEAVE: usize = 1003;
    const CMD_QUIT: usize = 1004;

    #[repr(C)]
    struct CopyDataStruct {
        dw_data: usize,
        cb_data: u32,
        lp_data: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetCurrentThreadId() -> u32;
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: unsafe extern "system" fn(HWND, LPARAM) -> i32, lparam: LPARAM) -> i32;
        fn GetWindowThreadProcessId(hwnd: HWND, process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: HWND) -> i32;
        fn GetWindowTextLengthW(hwnd: HWND) -> i32;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            attribute: u32,
            value: *const c_void,
            value_size: u32,
        ) -> i32;
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn apply_dark_titlebar() {
        const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
        const DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1: u32 = 19;

        unsafe extern "system" fn enum_cb(hwnd: HWND, target_pid: LPARAM) -> i32 {
            let mut pid: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == target_pid as u32
                && IsWindowVisible(hwnd) != 0
                && GetWindowTextLengthW(hwnd) > 0
            {
                let dark: i32 = 1;
                let ptr = (&dark as *const i32).cast::<c_void>();
                let size = std::mem::size_of::<i32>() as u32;
                if DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) != 0 {
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1,
                        ptr,
                        size,
                    );
                }
            }
            1
        }

        unsafe {
            let pid = GetCurrentProcessId();
            let _ = EnumWindows(enum_cb, pid as LPARAM);
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn close_handle(handle: *mut c_void) {
        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    pub fn acquire_or_forward(deep_link: Option<&str>) -> Option<*mut c_void> {
        let name = to_wide(MUTEX_NAME);
        let handle = unsafe { CreateMutexW(null(), 1, name.as_ptr()) };
        if handle.is_null() {
            return Some(null_mut());
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            let cls = to_wide(TRAY_CLASS);
            let existing = unsafe { FindWindowW(cls.as_ptr(), null()) };
            if !existing.is_null() {
                let payload = deep_link.unwrap_or("");
                let bytes = payload.as_bytes();
                let cds = CopyDataStruct {
                    dw_data: COPYDATA_MAGIC,
                    cb_data: bytes.len() as u32,
                    lp_data: bytes.as_ptr() as *mut c_void,
                };
                unsafe {
                    SendMessageW(
                        existing,
                        WM_COPYDATA,
                        0,
                        (&cds as *const CopyDataStruct) as LPARAM,
                    );
                }
            }
            close_handle(handle);
            return None;
        }
        Some(handle)
    }

    pub fn register_protocol() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let exe_str = exe.to_string_lossy();
        let command = format!("\"{exe_str}\" \"%1\"");

        let _ = set_reg_sz(r"Software\Classes\cpxcall", None, "URL:CPX Call");
        let _ = set_reg_sz(r"Software\Classes\cpxcall", Some("URL Protocol"), "");
        let _ = set_reg_sz(
            r"Software\Classes\cpxcall\shell\open\command",
            None,
            &command,
        );
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
        const VALUE_NAME: &str = "CPXCall";
        if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("executável atual: {e}"))?;
            let command = format!("\"{}\" {}", exe.to_string_lossy(), super::HIDDEN_FLAG);
            if set_reg_sz(RUN_KEY, Some(VALUE_NAME), &command) {
                Ok(())
            } else {
                Err("não foi possível gravar chave de inicialização no registro".to_owned())
            }
        } else {
            let sub_w = to_wide(RUN_KEY);
            let val_w = to_wide(VALUE_NAME);
            let mut hkey: HKEY = null_mut();
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    sub_w.as_ptr(),
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    null(),
                    &mut hkey,
                    null_mut(),
                )
            };
            if rc == 0 && !hkey.is_null() {
                unsafe {
                    let _ = RegDeleteValueW(hkey, val_w.as_ptr());
                    let _ = RegCloseKey(hkey);
                }
            }
            Ok(())
        }
    }

    fn set_reg_sz(subkey: &str, value_name: Option<&str>, data: &str) -> bool {
        let sub_w = to_wide(subkey);
        let mut hkey: HKEY = null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sub_w.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                null(),
                &mut hkey,
                null_mut(),
            )
        };
        if rc != 0 || hkey.is_null() {
            return false;
        }
        let val_w = value_name.map(to_wide);
        let data_w = to_wide(data);
        let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;
        let ok = unsafe {
            RegSetValueExW(
                hkey,
                val_w.as_ref().map_or(null(), |v| v.as_ptr()),
                0,
                REG_SZ,
                data_w.as_ptr().cast::<u8>(),
                byte_len,
            ) == 0
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        ok
    }

    struct TrayCtx {
        emit: Arc<dyn Fn(TrayEvent) + Send + Sync>,
    }

    thread_local! {
        static TRAY_CTX: RefCell<Option<TrayCtx>> = const { RefCell::new(None) };
    }

    pub struct WinTray {
        hwnd: Arc<AtomicUsize>,
        tid: Arc<AtomicU32>,
        thread: Option<JoinHandle<()>>,
    }

    impl WinTray {
        pub fn start(on_event: impl Fn(TrayEvent) + Send + Sync + 'static) -> Option<Self> {
            let hwnd = Arc::new(AtomicUsize::new(0));
            let tid = Arc::new(AtomicU32::new(0));
            let hwnd_c = hwnd.clone();
            let tid_c = tid.clone();
            let emit: Arc<dyn Fn(TrayEvent) + Send + Sync> = Arc::new(on_event);
            let thread = std::thread::Builder::new()
                .name("cpx-win-tray".to_owned())
                .spawn(move || run_tray_loop(emit, hwnd_c, tid_c))
                .ok()?;
            Some(Self {
                hwnd,
                tid,
                thread: Some(thread),
            })
        }

        pub fn set_tooltip(&self, text: &str) {
            let raw_hwnd = self.hwnd.load(Ordering::Relaxed);
            if raw_hwnd == 0 {
                return;
            }
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = raw_hwnd as HWND;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_TIP;
            fill_tip(&mut nid.szTip, text);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    impl Drop for WinTray {
        fn drop(&mut self) {
            let raw_hwnd = self.hwnd.swap(0, Ordering::Relaxed);
            if raw_hwnd != 0 {
                let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = raw_hwnd as HWND;
                nid.uID = TRAY_ICON_ID;
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                }
            }
            let tid = self.tid.load(Ordering::Relaxed);
            if tid != 0 {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn fill_tip(buf: &mut [u16; 128], text: &str) {
        buf.fill(0);
        for (dst, ch) in buf.iter_mut().take(127).zip(text.encode_utf16()) {
            *dst = ch;
        }
    }

    fn run_tray_loop(
        emit: Arc<dyn Fn(TrayEvent) + Send + Sync>,
        hwnd_out: Arc<AtomicUsize>,
        tid_out: Arc<AtomicU32>,
    ) {
        tid_out.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
        TRAY_CTX.with(|c| {
            *c.borrow_mut() = Some(TrayCtx { emit });
        });

        let class_w = to_wide(TRAY_CLASS);
        let hinst = unsafe { GetModuleHandleW(null()) };
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_w.as_ptr(),
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_w.as_ptr(),
                class_w.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            )
        };
        if hwnd.is_null() {
            TRAY_CTX.with(|c| *c.borrow_mut() = None);
            return;
        }
        hwnd_out.store(hwnd as usize, Ordering::Relaxed);

        #[allow(clippy::manual_dangling_ptr)]
        let mut icon = unsafe { LoadIconW(hinst, 1usize as *const u16) };
        if icon.is_null() {
            icon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = icon;
        fill_tip(&mut nid.szTip, "CPX Call");
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }

        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyWindow(hwnd);
        }
        hwnd_out.store(0, Ordering::Relaxed);
        TRAY_CTX.with(|c| *c.borrow_mut() = None);
    }

    fn emit_event(ev: TrayEvent) {
        TRAY_CTX.with(|c| {
            if let Ok(guard) = c.try_borrow() {
                if let Some(ctx) = guard.as_ref() {
                    (ctx.emit)(ev);
                }
            }
        });
    }

    fn show_context_menu(hwnd: HWND) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let s_open = to_wide("Abrir CPX Call");
            let s_mute = to_wide("Mutar / Desmutar microfone");
            let s_leave = to_wide("Sair da sala atual");
            let s_quit = to_wide("Sair do CPX Call");
            let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW, s_open.as_ptr());
            let _ = AppendMenuW(menu, MF_STRING, CMD_MUTE, s_mute.as_ptr());
            let _ = AppendMenuW(menu, MF_STRING, CMD_LEAVE, s_leave.as_ptr());
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, s_quit.as_ptr());

            let mut pt = POINT { x: 0, y: 0 };
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            let _ = DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_ICON => {
                let mouse_msg = (lparam as u32) & 0xFFFF;
                if mouse_msg == WM_LBUTTONUP || mouse_msg == WM_LBUTTONDBLCLK {
                    emit_event(TrayEvent::ShowWindow);
                } else if mouse_msg == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                }
                0
            }
            WM_COMMAND => {
                match wparam & 0xFFFF {
                    CMD_SHOW => emit_event(TrayEvent::ShowWindow),
                    CMD_MUTE => emit_event(TrayEvent::ToggleMute),
                    CMD_LEAVE => emit_event(TrayEvent::LeaveRoom),
                    CMD_QUIT => emit_event(TrayEvent::Quit),
                    _ => {}
                }
                0
            }
            WM_COPYDATA => {
                let cds = &*(lparam as *const CopyDataStruct);
                if cds.dw_data == COPYDATA_MAGIC {
                    emit_event(TrayEvent::ShowWindow);
                    if cds.cb_data > 0 && !cds.lp_data.is_null() {
                        let bytes = std::slice::from_raw_parts(
                            cds.lp_data.cast::<u8>(),
                            cds.cb_data as usize,
                        );
                        if let Ok(text) = std::str::from_utf8(bytes) {
                            if let Some(target) = parse_cpx_deep_link(text) {
                                emit_event(TrayEvent::OpenDeepLink(target));
                            }
                        }
                    }
                }
                1
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{newer_release_version, parse_cpx_deep_link};

    #[test]
    fn compares_release_versions_for_update_banner() {
        assert_eq!(
            newer_release_version("app-v0.8.0", "0.7.1"),
            Some("0.8.0".to_owned())
        );
        assert_eq!(
            newer_release_version("v1.0.0", "0.7.1"),
            Some("1.0.0".to_owned())
        );
        assert_eq!(newer_release_version("app-v0.7.1", "0.7.1"), None);
        assert_eq!(newer_release_version("app-v0.6.0", "0.7.1"), None);
    }

    #[test]
    fn parses_cpxcall_scheme_and_web_links() {
        assert_eq!(
            parse_cpx_deep_link("cpxcall://room/sala-dos-amigos"),
            Some("sala-dos-amigos".to_owned())
        );
        assert_eq!(
            parse_cpx_deep_link("cpxcall://minha-call"),
            Some("minha-call".to_owned())
        );
        assert_eq!(
            parse_cpx_deep_link("cpxcall://invite/ABCD1234"),
            Some("?convite=ABCD1234".to_owned())
        );
        assert_eq!(
            parse_cpx_deep_link("https://cpx-call.fly.dev/room/ranked-noite"),
            Some("ranked-noite".to_owned())
        );
        assert_eq!(
            parse_cpx_deep_link("https://cpx-call.fly.dev/?convite=XYZ9876"),
            Some("?convite=XYZ9876".to_owned())
        );
        assert_eq!(parse_cpx_deep_link("cpxcall://\nbad"), None);
        assert_eq!(parse_cpx_deep_link("not-a-link"), None);
    }
}
