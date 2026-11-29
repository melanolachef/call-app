//! Shortcuts that work while another window (a game) has the focus.
//!
//! A low-level keyboard hook sees every key press system-wide, so it is kept
//! as narrow as possible: it compares the key with the push-to-talk key and the
//! mute/deafen shortcuts the page asked for (Ctrl+Shift+M / Ctrl+Shift+D unless
//! the person changed them), and drops everything else on the spot. It never blocks a key (the game still receives it). While the app's
//! own window is in front, the page handles its keys itself, so the hook stays
//! quiet to avoid doing everything twice.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;

use tauri::WebviewWindow;

/// What the page is told.
enum Event {
    Ptt(bool),
    ToggleMute,
    ToggleDeafen,
}

/// Virtual-key code of the push-to-talk key; 0 = not watching.
static PTT_VK: AtomicU32 = AtomicU32::new(0);
static PTT_HELD: AtomicBool = AtomicBool::new(false);
static EVENTS: OnceLock<Sender<Event>> = OnceLock::new();

/// A shortcut packed in one number: virtual-key code in the low byte plus the
/// modifier bits below; 0 = turned off.
const CTRL: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const ALT: u32 = 1 << 10;
static MUTE: AtomicU32 = AtomicU32::new(CTRL | SHIFT | b'M' as u32);
static DEAFEN: AtomicU32 = AtomicU32::new(CTRL | SHIFT | b'D' as u32);

/// The page's mute and deafen shortcuts ("Ctrl+Shift+KeyM"; "" = off). A combo
/// the app can't read turns that shortcut off rather than guessing.
pub fn set_shortcuts(mute: &str, deafen: &str) {
    MUTE.store(combo_from(mute).unwrap_or(0), SeqCst);
    DEAFEN.store(combo_from(deafen).unwrap_or(0), SeqCst);
}

/// "Ctrl+Shift+KeyM" → packed shortcut. Modifiers come first, each at most
/// once; the last part is a `KeyboardEvent.code` that is not a modifier itself.
fn combo_from(combo: &str) -> Option<u32> {
    let mut parts: Vec<&str> = combo.split('+').collect();
    let code = parts.pop().filter(|code| !code.is_empty())?;
    let mut mods = 0;
    for part in parts {
        let bit = match part {
            "Ctrl" => CTRL,
            "Shift" => SHIFT,
            "Alt" => ALT,
            _ => return None,
        };
        if mods & bit != 0 {
            return None;
        }
        mods |= bit;
    }
    let vk = vk_from_code(code)?;
    if (0xA0..=0xA5).contains(&vk) {
        return None; // Shift/Ctrl/Alt alone: the page never sends that
    }
    Some(mods | vk)
}

pub fn set_ptt_key(code: &str) {
    let vk = vk_from_code(code).unwrap_or(0);
    // Changing or clearing the key while it is held must not leave the mic open.
    if PTT_VK.swap(vk, SeqCst) != vk && PTT_HELD.swap(false, SeqCst) {
        send(Event::Ptt(false));
    }
}

fn send(event: Event) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(event);
    }
}

/// Starts forwarding shortcuts to `window`'s page.
pub fn start(window: WebviewWindow) {
    let (tx, rx) = channel();
    let _ = EVENTS.set(tx);
    #[cfg(windows)]
    hook::start(&window);
    // The hook callback must return fast, so the page is called from here.
    std::thread::spawn(move || {
        for event in rx {
            let call = match event {
                Event::Ptt(down) => format!("ptt({down})"),
                Event::ToggleMute => "toggleMute()".to_owned(),
                Event::ToggleDeafen => "toggleDeafen()".to_owned(),
            };
            let _ = window.eval(format!("window.cpxDesktop && window.cpxDesktop.{call}"));
        }
    });
}

/// `KeyboardEvent.code` → Windows virtual-key code, for the keys a person may
/// pick for push-to-talk in the voice settings.
fn vk_from_code(code: &str) -> Option<u32> {
    let one = |prefix: &str| code.strip_prefix(prefix).filter(|rest| rest.len() == 1);
    if let Some(c) = one("Key").and_then(|r| r.chars().next()) {
        return c.is_ascii_uppercase().then_some(c as u32); // VK_A..VK_Z = 'A'..'Z'
    }
    if let Some(c) = one("Digit").and_then(|r| r.chars().next()) {
        return c.is_ascii_digit().then_some(c as u32); // VK_0..VK_9 = '0'..'9'
    }
    if let Some(n) = code
        .strip_prefix("Numpad")
        .and_then(|r| r.parse::<u32>().ok())
    {
        return (n <= 9).then_some(0x60 + n);
    }
    if let Some(n) = code.strip_prefix('F').and_then(|r| r.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x70 + n - 1);
    }
    Some(match code {
        "Space" => 0x20,
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "ShiftLeft" => 0xA0,
        "ShiftRight" => 0xA1,
        "ControlLeft" => 0xA2,
        "ControlRight" => 0xA3,
        "AltLeft" => 0xA4,
        "AltRight" => 0xA5,
        "Backquote" => 0xC0,
        "Minus" => 0xBD,
        "Equal" => 0xBB,
        "BracketLeft" => 0xDB,
        "BracketRight" => 0xDD,
        "Backslash" => 0xDC,
        "IntlBackslash" => 0xE2,
        "Semicolon" => 0xBA,
        "Quote" => 0xDE,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Pause" => 0x13,
        "ScrollLock" => 0x91,
        _ => return None,
    })
}

#[cfg(windows)]
mod hook {
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::SeqCst};

    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, GetMessageW, SetWindowsHookExW, HC_ACTION,
        KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    use super::{send, Event, ALT, CTRL, DEAFEN, MUTE, PTT_HELD, PTT_VK, SHIFT};

    static OUR_WINDOW: AtomicIsize = AtomicIsize::new(0);
    static MUTE_HELD: AtomicBool = AtomicBool::new(false);
    static DEAFEN_HELD: AtomicBool = AtomicBool::new(false);

    pub fn start(window: &tauri::WebviewWindow) {
        if let Ok(hwnd) = window.hwnd() {
            OUR_WINDOW.store(hwnd.0 as isize, SeqCst);
        }
        // A low-level hook runs on the thread that installed it, which must
        // keep pumping messages.
        std::thread::spawn(|| unsafe {
            let module = GetModuleHandleW(null_mut());
            if SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0).is_null() {
                eprintln!("CPX Call: não deu para instalar os atalhos globais");
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
        });
    }

    fn held(vk: u16) -> bool {
        // The high bit says the key is down right now.
        unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
    }

    /// Ctrl/Shift/Alt held right now, in the same bits as a packed shortcut.
    fn modifiers() -> u32 {
        [(VK_CONTROL, CTRL), (VK_SHIFT, SHIFT), (VK_MENU, ALT)]
            .into_iter()
            .filter(|&(vk, _)| held(vk))
            .map(|(_, bit)| bit)
            .sum()
    }

    unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let key = &*(lparam as *const KBDLLHOOKSTRUCT);
            let msg = wparam as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let app_in_front = GetForegroundWindow() as isize == OUR_WINDOW.load(SeqCst);
            let ptt = PTT_VK.load(SeqCst);

            if ptt != 0 && key.vkCode == ptt {
                if down && !app_in_front && !PTT_HELD.swap(true, SeqCst) {
                    send(Event::Ptt(true)); // key repeat doesn't resend
                } else if up && PTT_HELD.swap(false, SeqCst) {
                    send(Event::Ptt(false)); // even if the app came to the front meanwhile
                }
            }
            // Mute and deafen (Ctrl+Shift+M / Ctrl+Shift+D by default), once per
            // press, only with exactly the chosen modifiers held.
            for (shortcut, flag, event) in [
                (&MUTE, &MUTE_HELD, Event::ToggleMute),
                (&DEAFEN, &DEAFEN_HELD, Event::ToggleDeafen),
            ] {
                let shortcut = shortcut.load(SeqCst);
                if shortcut == 0 || key.vkCode != shortcut & 0xFF {
                    continue;
                }
                if down
                    && !flag.swap(true, SeqCst)
                    && !app_in_front
                    && modifiers() == shortcut & !0xFF
                {
                    send(event);
                } else if up {
                    flag.store(false, SeqCst);
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::{combo_from, vk_from_code, ALT, CTRL, SHIFT};

    #[test]
    fn reads_the_page_shortcuts() {
        assert_eq!(combo_from("Ctrl+Shift+KeyM"), Some(CTRL | SHIFT | 0x4D));
        assert_eq!(combo_from("Alt+F9"), Some(ALT | 0x78));
        assert_eq!(combo_from("Numpad5"), Some(0x65));
        assert_eq!(
            combo_from("Ctrl+Alt+Shift+Digit1"),
            Some(CTRL | ALT | SHIFT | 0x31)
        );
    }

    #[test]
    fn rejects_shortcuts_it_cannot_watch() {
        for combo in [
            "",
            "Ctrl+",
            "Ctrl+Ctrl+KeyM",
            "Meta+KeyM",
            "ctrl+KeyM",
            "Ctrl+ShiftLeft",
            "Ctrl+MediaPlay",
        ] {
            assert_eq!(combo_from(combo), None, "{combo}");
        }
    }

    #[test]
    fn maps_the_usual_push_to_talk_keys() {
        assert_eq!(vk_from_code("KeyV"), Some(0x56));
        assert_eq!(vk_from_code("Digit4"), Some(0x34));
        assert_eq!(vk_from_code("F13"), Some(0x7C));
        assert_eq!(vk_from_code("Numpad0"), Some(0x60));
        assert_eq!(vk_from_code("Backquote"), Some(0xC0));
        assert_eq!(vk_from_code("AltLeft"), Some(0xA4));
        assert_eq!(vk_from_code("Space"), Some(0x20));
    }

    #[test]
    fn rejects_unknown_codes() {
        for code in [
            "",
            "Keyv",
            "KeyAB",
            "Digit",
            "F0",
            "F25",
            "Numpad10",
            "MediaPlay",
        ] {
            assert_eq!(vk_from_code(code), None, "{code}");
        }
    }
}
