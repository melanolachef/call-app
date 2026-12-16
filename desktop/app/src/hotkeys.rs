//! Global hotkeys & Push-to-Talk (PTT) listener for the native `cpx-app`.
//!
//! On Linux:
//! 1. **X11 XInput2** (`libX11.so.6` + `libXi.so.6`, loaded dynamically with
//!    zero `-dev` headers): subscribes to raw key/mouse events on the root
//!    window so PTT, Mute and Deafen work with games in focus without
//!    swallowing any keys.
//! 2. **Linux `evdev` fallback** (Wayland / COSMIC / GNOME 46 / Sway when the
//!    user is in the `input` group): polls readable `/dev/input/event*`
//!    devices directly using kernel `input_event` structs.
//!
//! When neither backend is available (e.g. headless CI or Wayland without
//! `input` group), the service stays inactive and exposes a human-readable
//! Portuguese status string for Settings.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Logical key / mouse-button identifier matching `AppConfig.voice` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    Space,
    Tab,
    CapsLock,
    Escape,
    Backquote,
    ControlLeft,
    ControlRight,
    ShiftLeft,
    ShiftRight,
    AltLeft,
    AltRight,
    MouseMiddle,
    Mouse4,
    Mouse5,
}

impl KeyCode {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.len() == 1 {
            let ch = s.chars().next()?.to_ascii_uppercase();
            return match ch {
                'A' => Some(Self::KeyA),
                'B' => Some(Self::KeyB),
                'C' => Some(Self::KeyC),
                'D' => Some(Self::KeyD),
                'E' => Some(Self::KeyE),
                'F' => Some(Self::KeyF),
                'G' => Some(Self::KeyG),
                'H' => Some(Self::KeyH),
                'I' => Some(Self::KeyI),
                'J' => Some(Self::KeyJ),
                'K' => Some(Self::KeyK),
                'L' => Some(Self::KeyL),
                'M' => Some(Self::KeyM),
                'N' => Some(Self::KeyN),
                'O' => Some(Self::KeyO),
                'P' => Some(Self::KeyP),
                'Q' => Some(Self::KeyQ),
                'R' => Some(Self::KeyR),
                'S' => Some(Self::KeyS),
                'T' => Some(Self::KeyT),
                'U' => Some(Self::KeyU),
                'V' => Some(Self::KeyV),
                'W' => Some(Self::KeyW),
                'X' => Some(Self::KeyX),
                'Y' => Some(Self::KeyY),
                'Z' => Some(Self::KeyZ),
                '0' => Some(Self::Digit0),
                '1' => Some(Self::Digit1),
                '2' => Some(Self::Digit2),
                '3' => Some(Self::Digit3),
                '4' => Some(Self::Digit4),
                '5' => Some(Self::Digit5),
                '6' => Some(Self::Digit6),
                '7' => Some(Self::Digit7),
                '8' => Some(Self::Digit8),
                '9' => Some(Self::Digit9),
                _ => None,
            };
        }
        match s.to_ascii_lowercase().as_str() {
            "keya" => Some(Self::KeyA),
            "keyb" => Some(Self::KeyB),
            "keyc" => Some(Self::KeyC),
            "keyd" => Some(Self::KeyD),
            "keye" => Some(Self::KeyE),
            "keyf" => Some(Self::KeyF),
            "keyg" => Some(Self::KeyG),
            "keyh" => Some(Self::KeyH),
            "keyi" => Some(Self::KeyI),
            "keyj" => Some(Self::KeyJ),
            "keyk" => Some(Self::KeyK),
            "keyl" => Some(Self::KeyL),
            "keym" => Some(Self::KeyM),
            "keyn" => Some(Self::KeyN),
            "keyo" => Some(Self::KeyO),
            "keyp" => Some(Self::KeyP),
            "keyq" => Some(Self::KeyQ),
            "keyr" => Some(Self::KeyR),
            "keys" => Some(Self::KeyS),
            "keyt" => Some(Self::KeyT),
            "keyu" => Some(Self::KeyU),
            "keyv" => Some(Self::KeyV),
            "keyw" => Some(Self::KeyW),
            "keyx" => Some(Self::KeyX),
            "keyy" => Some(Self::KeyY),
            "keyz" => Some(Self::KeyZ),
            "digit0" => Some(Self::Digit0),
            "digit1" => Some(Self::Digit1),
            "digit2" => Some(Self::Digit2),
            "digit3" => Some(Self::Digit3),
            "digit4" => Some(Self::Digit4),
            "digit5" => Some(Self::Digit5),
            "digit6" => Some(Self::Digit6),
            "digit7" => Some(Self::Digit7),
            "digit8" => Some(Self::Digit8),
            "digit9" => Some(Self::Digit9),
            "numpad0" => Some(Self::Numpad0),
            "numpad1" => Some(Self::Numpad1),
            "numpad2" => Some(Self::Numpad2),
            "numpad3" => Some(Self::Numpad3),
            "numpad4" => Some(Self::Numpad4),
            "numpad5" => Some(Self::Numpad5),
            "numpad6" => Some(Self::Numpad6),
            "numpad7" => Some(Self::Numpad7),
            "numpad8" => Some(Self::Numpad8),
            "numpad9" => Some(Self::Numpad9),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            "f13" => Some(Self::F13),
            "f14" => Some(Self::F14),
            "f15" => Some(Self::F15),
            "f16" => Some(Self::F16),
            "f17" => Some(Self::F17),
            "f18" => Some(Self::F18),
            "f19" => Some(Self::F19),
            "f20" => Some(Self::F20),
            "f21" => Some(Self::F21),
            "f22" => Some(Self::F22),
            "f23" => Some(Self::F23),
            "f24" => Some(Self::F24),
            "space" => Some(Self::Space),
            "tab" => Some(Self::Tab),
            "capslock" => Some(Self::CapsLock),
            "escape" | "esc" => Some(Self::Escape),
            "backquote" | "grave" => Some(Self::Backquote),
            "controlleft" | "lctrl" => Some(Self::ControlLeft),
            "controlright" | "rctrl" => Some(Self::ControlRight),
            "shiftleft" | "lshift" => Some(Self::ShiftLeft),
            "shiftright" | "rshift" => Some(Self::ShiftRight),
            "altleft" | "lalt" => Some(Self::AltLeft),
            "altright" | "ralt" => Some(Self::AltRight),
            "mousemiddle" | "mouse2" => Some(Self::MouseMiddle),
            "mouse4" | "mouseback" => Some(Self::Mouse4),
            "mouse5" | "mouseforward" => Some(Self::Mouse5),
            _ => None,
        }
    }

    /// Returns true if this key is Ctrl, Shift, or Alt.
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Self::ControlLeft
                | Self::ControlRight
                | Self::ShiftLeft
                | Self::ShiftRight
                | Self::AltLeft
                | Self::AltRight
        )
    }

    /// Canonical code string stored in `AppConfig` (matching JS `KeyboardEvent.code`).
    pub fn as_code_str(self) -> &'static str {
        match self {
            Self::KeyA => "KeyA",
            Self::KeyB => "KeyB",
            Self::KeyC => "KeyC",
            Self::KeyD => "KeyD",
            Self::KeyE => "KeyE",
            Self::KeyF => "KeyF",
            Self::KeyG => "KeyG",
            Self::KeyH => "KeyH",
            Self::KeyI => "KeyI",
            Self::KeyJ => "KeyJ",
            Self::KeyK => "KeyK",
            Self::KeyL => "KeyL",
            Self::KeyM => "KeyM",
            Self::KeyN => "KeyN",
            Self::KeyO => "KeyO",
            Self::KeyP => "KeyP",
            Self::KeyQ => "KeyQ",
            Self::KeyR => "KeyR",
            Self::KeyS => "KeyS",
            Self::KeyT => "KeyT",
            Self::KeyU => "KeyU",
            Self::KeyV => "KeyV",
            Self::KeyW => "KeyW",
            Self::KeyX => "KeyX",
            Self::KeyY => "KeyY",
            Self::KeyZ => "KeyZ",
            Self::Digit0 => "Digit0",
            Self::Digit1 => "Digit1",
            Self::Digit2 => "Digit2",
            Self::Digit3 => "Digit3",
            Self::Digit4 => "Digit4",
            Self::Digit5 => "Digit5",
            Self::Digit6 => "Digit6",
            Self::Digit7 => "Digit7",
            Self::Digit8 => "Digit8",
            Self::Digit9 => "Digit9",
            Self::Numpad0 => "Numpad0",
            Self::Numpad1 => "Numpad1",
            Self::Numpad2 => "Numpad2",
            Self::Numpad3 => "Numpad3",
            Self::Numpad4 => "Numpad4",
            Self::Numpad5 => "Numpad5",
            Self::Numpad6 => "Numpad6",
            Self::Numpad7 => "Numpad7",
            Self::Numpad8 => "Numpad8",
            Self::Numpad9 => "Numpad9",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::F13 => "F13",
            Self::F14 => "F14",
            Self::F15 => "F15",
            Self::F16 => "F16",
            Self::F17 => "F17",
            Self::F18 => "F18",
            Self::F19 => "F19",
            Self::F20 => "F20",
            Self::F21 => "F21",
            Self::F22 => "F22",
            Self::F23 => "F23",
            Self::F24 => "F24",
            Self::Space => "Space",
            Self::Tab => "Tab",
            Self::CapsLock => "CapsLock",
            Self::Escape => "Escape",
            Self::Backquote => "Backquote",
            Self::ControlLeft => "ControlLeft",
            Self::ControlRight => "ControlRight",
            Self::ShiftLeft => "ShiftLeft",
            Self::ShiftRight => "ShiftRight",
            Self::AltLeft => "AltLeft",
            Self::AltRight => "AltRight",
            Self::MouseMiddle => "MouseMiddle",
            Self::Mouse4 => "Mouse4",
            Self::Mouse5 => "Mouse5",
        }
    }

    /// Maps Linux kernel `evdev` key/button codes (`/usr/include/linux/input-event-codes.h`).
    #[allow(dead_code)]
    pub fn from_evdev(code: u16) -> Option<Self> {
        match code {
            1 => Some(Self::Escape),
            2 => Some(Self::Digit1),
            3 => Some(Self::Digit2),
            4 => Some(Self::Digit3),
            5 => Some(Self::Digit4),
            6 => Some(Self::Digit5),
            7 => Some(Self::Digit6),
            8 => Some(Self::Digit7),
            9 => Some(Self::Digit8),
            10 => Some(Self::Digit9),
            11 => Some(Self::Digit0),
            15 => Some(Self::Tab),
            16 => Some(Self::KeyQ),
            17 => Some(Self::KeyW),
            18 => Some(Self::KeyE),
            19 => Some(Self::KeyR),
            20 => Some(Self::KeyT),
            21 => Some(Self::KeyY),
            22 => Some(Self::KeyU),
            23 => Some(Self::KeyI),
            24 => Some(Self::KeyO),
            25 => Some(Self::KeyP),
            29 => Some(Self::ControlLeft),
            30 => Some(Self::KeyA),
            31 => Some(Self::KeyS),
            32 => Some(Self::KeyD),
            33 => Some(Self::KeyF),
            34 => Some(Self::KeyG),
            35 => Some(Self::KeyH),
            36 => Some(Self::KeyJ),
            37 => Some(Self::KeyK),
            38 => Some(Self::KeyL),
            41 => Some(Self::Backquote),
            42 => Some(Self::ShiftLeft),
            44 => Some(Self::KeyZ),
            45 => Some(Self::KeyX),
            46 => Some(Self::KeyC),
            47 => Some(Self::KeyV),
            48 => Some(Self::KeyB),
            49 => Some(Self::KeyN),
            50 => Some(Self::KeyM),
            54 => Some(Self::ShiftRight),
            56 => Some(Self::AltLeft),
            57 => Some(Self::Space),
            58 => Some(Self::CapsLock),
            59 => Some(Self::F1),
            60 => Some(Self::F2),
            61 => Some(Self::F3),
            62 => Some(Self::F4),
            63 => Some(Self::F5),
            64 => Some(Self::F6),
            65 => Some(Self::F7),
            66 => Some(Self::F8),
            67 => Some(Self::F9),
            68 => Some(Self::F10),
            71 => Some(Self::Numpad7),
            72 => Some(Self::Numpad8),
            73 => Some(Self::Numpad9),
            75 => Some(Self::Numpad4),
            76 => Some(Self::Numpad5),
            77 => Some(Self::Numpad6),
            79 => Some(Self::Numpad1),
            80 => Some(Self::Numpad2),
            81 => Some(Self::Numpad3),
            82 => Some(Self::Numpad0),
            87 => Some(Self::F11),
            88 => Some(Self::F12),
            97 => Some(Self::ControlRight),
            100 => Some(Self::AltRight),
            183 => Some(Self::F13),
            184 => Some(Self::F14),
            185 => Some(Self::F15),
            186 => Some(Self::F16),
            187 => Some(Self::F17),
            188 => Some(Self::F18),
            189 => Some(Self::F19),
            190 => Some(Self::F20),
            191 => Some(Self::F21),
            192 => Some(Self::F22),
            193 => Some(Self::F23),
            194 => Some(Self::F24),
            0x112 => Some(Self::MouseMiddle),
            0x113 => Some(Self::Mouse4),
            0x114 => Some(Self::Mouse5),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn from_x11_button(button: i32) -> Option<Self> {
        match button {
            2 => Some(Self::MouseMiddle),
            8 => Some(Self::Mouse4),
            9 => Some(Self::Mouse5),
            _ => None,
        }
    }

    /// Maps Windows Virtual-Key codes (`KBDLLHOOKSTRUCT.vkCode`).
    #[allow(dead_code)]
    pub fn from_vk(vk: u32) -> Option<Self> {
        match vk {
            0x41 => Some(Self::KeyA),
            0x42 => Some(Self::KeyB),
            0x43 => Some(Self::KeyC),
            0x44 => Some(Self::KeyD),
            0x45 => Some(Self::KeyE),
            0x46 => Some(Self::KeyF),
            0x47 => Some(Self::KeyG),
            0x48 => Some(Self::KeyH),
            0x49 => Some(Self::KeyI),
            0x4A => Some(Self::KeyJ),
            0x4B => Some(Self::KeyK),
            0x4C => Some(Self::KeyL),
            0x4D => Some(Self::KeyM),
            0x4E => Some(Self::KeyN),
            0x4F => Some(Self::KeyO),
            0x50 => Some(Self::KeyP),
            0x51 => Some(Self::KeyQ),
            0x52 => Some(Self::KeyR),
            0x53 => Some(Self::KeyS),
            0x54 => Some(Self::KeyT),
            0x55 => Some(Self::KeyU),
            0x56 => Some(Self::KeyV),
            0x57 => Some(Self::KeyW),
            0x58 => Some(Self::KeyX),
            0x59 => Some(Self::KeyY),
            0x5A => Some(Self::KeyZ),
            0x30 => Some(Self::Digit0),
            0x31 => Some(Self::Digit1),
            0x32 => Some(Self::Digit2),
            0x33 => Some(Self::Digit3),
            0x34 => Some(Self::Digit4),
            0x35 => Some(Self::Digit5),
            0x36 => Some(Self::Digit6),
            0x37 => Some(Self::Digit7),
            0x38 => Some(Self::Digit8),
            0x39 => Some(Self::Digit9),
            0x60 => Some(Self::Numpad0),
            0x61 => Some(Self::Numpad1),
            0x62 => Some(Self::Numpad2),
            0x63 => Some(Self::Numpad3),
            0x64 => Some(Self::Numpad4),
            0x65 => Some(Self::Numpad5),
            0x66 => Some(Self::Numpad6),
            0x67 => Some(Self::Numpad7),
            0x68 => Some(Self::Numpad8),
            0x69 => Some(Self::Numpad9),
            0x70 => Some(Self::F1),
            0x71 => Some(Self::F2),
            0x72 => Some(Self::F3),
            0x73 => Some(Self::F4),
            0x74 => Some(Self::F5),
            0x75 => Some(Self::F6),
            0x76 => Some(Self::F7),
            0x77 => Some(Self::F8),
            0x78 => Some(Self::F9),
            0x79 => Some(Self::F10),
            0x7A => Some(Self::F11),
            0x7B => Some(Self::F12),
            0x7C => Some(Self::F13),
            0x7D => Some(Self::F14),
            0x7E => Some(Self::F15),
            0x7F => Some(Self::F16),
            0x80 => Some(Self::F17),
            0x81 => Some(Self::F18),
            0x82 => Some(Self::F19),
            0x83 => Some(Self::F20),
            0x84 => Some(Self::F21),
            0x85 => Some(Self::F22),
            0x86 => Some(Self::F23),
            0x87 => Some(Self::F24),
            0x20 => Some(Self::Space),
            0x09 => Some(Self::Tab),
            0x14 => Some(Self::CapsLock),
            0x1B => Some(Self::Escape),
            0xC0 => Some(Self::Backquote),
            0xA2 => Some(Self::ControlLeft),
            0xA3 => Some(Self::ControlRight),
            0xA0 => Some(Self::ShiftLeft),
            0xA1 => Some(Self::ShiftRight),
            0xA4 => Some(Self::AltLeft),
            0xA5 => Some(Self::AltRight),
            _ => None,
        }
    }
}

/// Keyboard shortcut with optional `Ctrl`/`Shift`/`Alt` modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: KeyCode,
}

impl Shortcut {
    pub fn parse(spec: &str) -> Option<Self> {
        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut key = None;
        for part in spec.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "shift" => shift = true,
                "alt" => alt = true,
                other => {
                    key = KeyCode::parse(other);
                }
            }
        }
        Some(Self {
            ctrl,
            shift,
            alt,
            key: key?,
        })
    }

    pub fn to_spec(self) -> String {
        let mut parts = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.alt {
            parts.push("Alt");
        }
        parts.push(self.key.as_code_str());
        parts.join("+")
    }
}

/// Which setting field is currently waiting for a recorded key/combo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureTarget {
    PttKey,
    MuteShortcut,
    DeafenShortcut,
    #[allow(dead_code)]
    SoundShortcut(usize),
}

/// Active global shortcut bindings.
#[derive(Clone, Debug, Default)]
pub struct HotkeyConfig {
    pub ptt_key: Option<KeyCode>,
    pub mute_shortcut: Option<Shortcut>,
    pub deafen_shortcut: Option<Shortcut>,
    pub sound_shortcuts: Vec<Option<Shortcut>>,
    pub capturing: Option<CaptureTarget>,
}

impl HotkeyConfig {
    pub fn from_strings(ptt_key: &str, mute_shortcut: &str, deafen_shortcut: &str) -> Self {
        Self {
            ptt_key: KeyCode::parse(ptt_key),
            mute_shortcut: Shortcut::parse(mute_shortcut),
            deafen_shortcut: Shortcut::parse(deafen_shortcut),
            sound_shortcuts: Vec::new(),
            capturing: None,
        }
    }
}

/// Events fired by the background global hotkey listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    PttChanged(bool),
    ToggleMute,
    ToggleDeafen,
    PlaySound(usize),
    Captured { target: CaptureTarget, spec: String },
    CaptureCancelled,
}

#[derive(Default)]
#[allow(dead_code)]
struct Modifiers {
    ctrl_l: bool,
    ctrl_r: bool,
    shift_l: bool,
    shift_r: bool,
    alt_l: bool,
    alt_r: bool,
    ptt_down: bool,
}

#[allow(dead_code)]
impl Modifiers {
    fn ctrl(&self) -> bool {
        self.ctrl_l || self.ctrl_r
    }
    fn shift(&self) -> bool {
        self.shift_l || self.shift_r
    }
    fn alt(&self) -> bool {
        self.alt_l || self.alt_r
    }

    fn process_key(
        &mut self,
        key: KeyCode,
        pressed: bool,
        cfg: &HotkeyConfig,
        emit: &dyn Fn(HotkeyEvent),
    ) {
        match key {
            KeyCode::ControlLeft => self.ctrl_l = pressed,
            KeyCode::ControlRight => self.ctrl_r = pressed,
            KeyCode::ShiftLeft => self.shift_l = pressed,
            KeyCode::ShiftRight => self.shift_r = pressed,
            KeyCode::AltLeft => self.alt_l = pressed,
            KeyCode::AltRight => self.alt_r = pressed,
            _ => {}
        }

        // Interactive shortcut recorder mode (Settings / Soundpad editor).
        if let Some(target) = cfg.capturing {
            if pressed {
                if key == KeyCode::Escape {
                    emit(HotkeyEvent::CaptureCancelled);
                    return;
                }
                match target {
                    CaptureTarget::PttKey => {
                        emit(HotkeyEvent::Captured {
                            target,
                            spec: key.as_code_str().to_owned(),
                        });
                    }
                    CaptureTarget::MuteShortcut
                    | CaptureTarget::DeafenShortcut
                    | CaptureTarget::SoundShortcut(_) => {
                        if !key.is_modifier() {
                            let spec = Shortcut {
                                ctrl: self.ctrl(),
                                shift: self.shift(),
                                alt: self.alt(),
                                key,
                            }
                            .to_spec();
                            emit(HotkeyEvent::Captured { target, spec });
                        }
                    }
                }
            }
            return;
        }

        if cfg.ptt_key == Some(key) && pressed != self.ptt_down {
            self.ptt_down = pressed;
            emit(HotkeyEvent::PttChanged(pressed));
        }

        if pressed {
            if let Some(sc) = cfg.mute_shortcut {
                if sc.key == key
                    && sc.ctrl == self.ctrl()
                    && sc.shift == self.shift()
                    && sc.alt == self.alt()
                {
                    emit(HotkeyEvent::ToggleMute);
                }
            }
            if let Some(sc) = cfg.deafen_shortcut {
                if sc.key == key
                    && sc.ctrl == self.ctrl()
                    && sc.shift == self.shift()
                    && sc.alt == self.alt()
                {
                    emit(HotkeyEvent::ToggleDeafen);
                }
            }
            for (idx, sc_opt) in cfg.sound_shortcuts.iter().enumerate() {
                if let Some(sc) = sc_opt {
                    if sc.key == key
                        && sc.ctrl == self.ctrl()
                        && sc.shift == self.shift()
                        && sc.alt == self.alt()
                    {
                        emit(HotkeyEvent::PlaySound(idx));
                    }
                }
            }
        }
    }
}

/// Running background global hotkey service. Dropping stops the listener thread.
pub struct HotkeyService {
    cfg: Arc<Mutex<HotkeyConfig>>,
    stop: Arc<AtomicBool>,
    backend_label: String,
    #[cfg(windows)]
    win_thread_id: Arc<std::sync::atomic::AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl HotkeyService {
    pub fn start(
        initial: HotkeyConfig,
        on_event: impl Fn(HotkeyEvent) + Send + Sync + 'static,
    ) -> Self {
        let cfg = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let emit: Arc<dyn Fn(HotkeyEvent) + Send + Sync> = Arc::new(on_event);

        #[cfg(target_os = "linux")]
        {
            // Prefer X11 XInput2 when DISPLAY is available and we are not on pure Wayland.
            if let Ok(listener) = linux_xinput2::XInput2Listener::open() {
                let cfg_c = cfg.clone();
                let stop_c = stop.clone();
                let emit_c = emit.clone();
                let thread = std::thread::Builder::new()
                    .name("cpx-hotkeys-xi2".to_owned())
                    .spawn(move || listener.run(cfg_c, stop_c, emit_c))
                    .ok();
                if thread.is_some() {
                    return Self {
                        cfg,
                        stop,
                        backend_label: "Atalhos globais ativos (Linux X11 XInput2)".to_owned(),
                        thread,
                    };
                }
            }

            // Fallback: Linux evdev (works on Wayland / COSMIC / GNOME 46 when in `input` group).
            if let Ok(listener) = linux_evdev::EvdevListener::open() {
                let count = listener.device_count();
                let cfg_c = cfg.clone();
                let stop_c = stop.clone();
                let emit_c = emit;
                let thread = std::thread::Builder::new()
                    .name("cpx-hotkeys-evdev".to_owned())
                    .spawn(move || listener.run(cfg_c, stop_c, emit_c))
                    .ok();
                if thread.is_some() {
                    return Self {
                        cfg,
                        stop,
                        backend_label: format!(
                            "Atalhos globais ativos (Linux evdev · {count} disp.)"
                        ),
                        thread,
                    };
                }
            }

            let hint = if crate::wayland_portal::is_wayland_session() {
                "Wayland sem grupo input: adicione seu usuário ao grupo 'input' para PTT global"
            } else {
                "Atalhos globais indisponíveis (sem X11/evdev)"
            };
            Self {
                cfg,
                stop,
                backend_label: hint.to_owned(),
                thread: None,
            }
        }

        #[cfg(windows)]
        {
            let win_thread_id = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let tid_c = win_thread_id.clone();
            let cfg_c = cfg.clone();
            let stop_c = stop.clone();
            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
            let thread = std::thread::Builder::new()
                .name("cpx-hotkeys-win32".to_owned())
                .spawn(move || {
                    windows_hooks::run(cfg_c, stop_c, emit, tid_c, ready_tx);
                })
                .ok();
            let ok = thread.is_some()
                && matches!(
                    ready_rx.recv_timeout(std::time::Duration::from_secs(2)),
                    Ok(Ok(()))
                );
            if ok {
                return Self {
                    cfg,
                    stop,
                    backend_label: "Atalhos globais ativos (Windows Win32)".to_owned(),
                    win_thread_id,
                    thread,
                };
            }
            Self {
                cfg,
                stop,
                backend_label: "Atalhos globais indisponíveis neste ambiente Windows".to_owned(),
                win_thread_id,
                thread: None,
            }
        }

        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = emit;
            Self {
                cfg,
                stop,
                backend_label: "Atalhos globais no cliente nativo: em breve neste SO".to_owned(),
                thread: None,
            }
        }
    }

    pub fn update(&self, next: HotkeyConfig) {
        if let Ok(mut guard) = self.cfg.lock() {
            let capturing = guard.capturing;
            *guard = next;
            guard.capturing = capturing;
        }
    }

    pub fn begin_capture(&self, target: CaptureTarget) {
        if let Ok(mut guard) = self.cfg.lock() {
            guard.capturing = Some(target);
        }
    }

    pub fn cancel_capture(&self) {
        if let Ok(mut guard) = self.cfg.lock() {
            guard.capturing = None;
        }
    }

    pub fn backend_status(&self) -> &str {
        &self.backend_label
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let tid = self.win_thread_id.load(Ordering::Relaxed);
            if tid != 0 {
                windows_hooks::post_quit(tid);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_xinput2 {
    use std::ffi::{c_char, c_int, c_uchar, c_uint, c_ulong, c_void};
    use std::ptr::null;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::{HotkeyConfig, HotkeyEvent, KeyCode, Modifiers};

    const RTLD_NOW: c_int = 2;
    const GENERIC_EVENT: c_int = 35;
    const XI_ALL_MASTER_DEVICES: c_int = 1;
    const XI_RAW_KEY_PRESS: c_int = 13;
    const XI_RAW_KEY_RELEASE: c_int = 14;
    const XI_RAW_BUTTON_PRESS: c_int = 15;
    const XI_RAW_BUTTON_RELEASE: c_int = 16;
    const POLLIN: i16 = 0x0001;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    #[repr(C)]
    struct XIEventMask {
        deviceid: c_int,
        mask_len: c_int,
        mask: *mut c_uchar,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct XGenericEventCookie {
        type_: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        extension: c_int,
        evtype: c_int,
        cookie: c_uint,
        data: *mut c_void,
    }

    #[repr(C)]
    struct XIValuatorState {
        mask_len: c_int,
        mask: *mut c_uchar,
        values: *mut f64,
    }

    #[repr(C)]
    struct XIRawEvent {
        _type: c_int,
        serial: c_ulong,
        send_event: c_int,
        display: *mut c_void,
        extension: c_int,
        evtype: c_int,
        time: c_ulong,
        deviceid: c_int,
        sourceid: c_int,
        detail: c_int,
        flags: c_int,
        valuators: XIValuatorState,
        raw_values: *mut f64,
    }

    #[repr(C)]
    union XEvent {
        type_: c_int,
        xcookie: XGenericEventCookie,
        pad: [c_ulong; 24],
    }

    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    }

    type FnXOpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type FnXCloseDisplay = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXDefaultRootWindow = unsafe extern "C" fn(*mut c_void) -> c_ulong;
    type FnXConnectionNumber = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXQueryExtension = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *mut c_int,
        *mut c_int,
        *mut c_int,
    ) -> c_int;
    type FnXPending = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXNextEvent = unsafe extern "C" fn(*mut c_void, *mut XEvent) -> c_int;
    type FnXGetEventData = unsafe extern "C" fn(*mut c_void, *mut XGenericEventCookie) -> c_int;
    type FnXFreeEventData = unsafe extern "C" fn(*mut c_void, *mut XGenericEventCookie);
    type FnXFlush = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnXISelectEvents =
        unsafe extern "C" fn(*mut c_void, c_ulong, *mut XIEventMask, c_int) -> c_int;

    unsafe fn xsym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Result<T, String> {
        let ptr = dlsym(lib, name.as_ptr().cast());
        if ptr.is_null() {
            return Err("símbolo X11/XI2 ausente".to_owned());
        }
        Ok(std::mem::transmute_copy(&ptr))
    }

    pub struct XInput2Listener {
        x11: *mut c_void,
        xi: *mut c_void,
        display: *mut c_void,
        xi_opcode: c_int,
        x_close: FnXCloseDisplay,
        x_conn_num: FnXConnectionNumber,
        x_pending: FnXPending,
        x_next_event: FnXNextEvent,
        x_get_event_data: FnXGetEventData,
        x_free_event_data: FnXFreeEventData,
    }

    // SAFETY: owns its dedicated X11 Display connection, used strictly on one listener thread.
    unsafe impl Send for XInput2Listener {}

    impl XInput2Listener {
        pub fn open() -> Result<Self, String> {
            unsafe {
                let x11 = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
                if x11.is_null() {
                    return Err("libX11.so.6 indisponível".to_owned());
                }
                let xi = dlopen(c"libXi.so.6".as_ptr(), RTLD_NOW);
                if xi.is_null() {
                    dlclose(x11);
                    return Err("libXi.so.6 indisponível".to_owned());
                }

                let load_res = (|| -> Result<Self, String> {
                    let x_open: FnXOpenDisplay = xsym(x11, b"XOpenDisplay\0")?;
                    let x_close: FnXCloseDisplay = xsym(x11, b"XCloseDisplay\0")?;
                    let x_root: FnXDefaultRootWindow = xsym(x11, b"XDefaultRootWindow\0")?;
                    let x_conn_num: FnXConnectionNumber = xsym(x11, b"XConnectionNumber\0")?;
                    let x_query_ext: FnXQueryExtension = xsym(x11, b"XQueryExtension\0")?;
                    let x_pending: FnXPending = xsym(x11, b"XPending\0")?;
                    let x_next_event: FnXNextEvent = xsym(x11, b"XNextEvent\0")?;
                    let x_get_event_data: FnXGetEventData = xsym(x11, b"XGetEventData\0")?;
                    let x_free_event_data: FnXFreeEventData = xsym(x11, b"XFreeEventData\0")?;
                    let x_flush: FnXFlush = xsym(x11, b"XFlush\0")?;
                    let xi_select: FnXISelectEvents = xsym(xi, b"XISelectEvents\0")?;

                    let display = x_open(null());
                    if display.is_null() {
                        return Err("DISPLAY X11 indisponível".to_owned());
                    }

                    let mut xi_opcode: c_int = 0;
                    let mut first_ev: c_int = 0;
                    let mut first_err: c_int = 0;
                    if x_query_ext(
                        display,
                        c"XInputExtension".as_ptr(),
                        &mut xi_opcode,
                        &mut first_ev,
                        &mut first_err,
                    ) == 0
                    {
                        x_close(display);
                        return Err("XInput2 não suportado".to_owned());
                    }

                    let mut mask_bytes = [0u8; 4];
                    for ev in [
                        XI_RAW_KEY_PRESS,
                        XI_RAW_KEY_RELEASE,
                        XI_RAW_BUTTON_PRESS,
                        XI_RAW_BUTTON_RELEASE,
                    ] {
                        mask_bytes[(ev >> 3) as usize] |= 1u8 << (ev & 7);
                    }
                    let mut evmask = XIEventMask {
                        deviceid: XI_ALL_MASTER_DEVICES,
                        mask_len: mask_bytes.len() as c_int,
                        mask: mask_bytes.as_mut_ptr(),
                    };
                    let root = x_root(display);
                    xi_select(display, root, &mut evmask, 1);
                    x_flush(display);

                    Ok(Self {
                        x11,
                        xi,
                        display,
                        xi_opcode,
                        x_close,
                        x_conn_num,
                        x_pending,
                        x_next_event,
                        x_get_event_data,
                        x_free_event_data,
                    })
                })();

                if load_res.is_err() {
                    dlclose(xi);
                    dlclose(x11);
                }
                load_res
            }
        }

        pub fn run(
            self,
            cfg: Arc<Mutex<HotkeyConfig>>,
            stop: Arc<AtomicBool>,
            emit: Arc<dyn Fn(HotkeyEvent) + Send + Sync>,
        ) {
            let mut mods = Modifiers::default();
            let fd = unsafe { (self.x_conn_num)(self.display) };
            let mut pfd = PollFd {
                fd,
                events: POLLIN,
                revents: 0,
            };

            while !stop.load(Ordering::Relaxed) {
                unsafe {
                    if (self.x_pending)(self.display) == 0 {
                        let rc = poll(&mut pfd, 1, 50);
                        if rc <= 0 {
                            continue;
                        }
                    }
                    while (self.x_pending)(self.display) > 0 && !stop.load(Ordering::Relaxed) {
                        let mut ev: XEvent = std::mem::zeroed();
                        (self.x_next_event)(self.display, &mut ev);
                        if ev.type_ != GENERIC_EVENT {
                            continue;
                        }
                        if (self.x_get_event_data)(self.display, &mut ev.xcookie) == 0 {
                            continue;
                        }
                        if ev.xcookie.extension == self.xi_opcode && !ev.xcookie.data.is_null() {
                            let raw = &*(ev.xcookie.data as *const XIRawEvent);
                            let (key_opt, pressed) = match ev.xcookie.evtype {
                                XI_RAW_KEY_PRESS => {
                                    (KeyCode::from_evdev((raw.detail - 8).max(0) as u16), true)
                                }
                                XI_RAW_KEY_RELEASE => {
                                    (KeyCode::from_evdev((raw.detail - 8).max(0) as u16), false)
                                }
                                XI_RAW_BUTTON_PRESS => (KeyCode::from_x11_button(raw.detail), true),
                                XI_RAW_BUTTON_RELEASE => {
                                    (KeyCode::from_x11_button(raw.detail), false)
                                }
                                _ => (None, false),
                            };
                            if let Some(key) = key_opt {
                                if let Ok(snapshot) = cfg.lock().map(|g| g.clone()) {
                                    mods.process_key(key, pressed, &snapshot, &*emit);
                                }
                            }
                        }
                        (self.x_free_event_data)(self.display, &mut ev.xcookie);
                    }
                }
            }
        }
    }

    impl Drop for XInput2Listener {
        fn drop(&mut self) {
            // SAFETY: close Display before dlclosing libXi (extension close-display hooks).
            unsafe {
                (self.x_close)(self.display);
                dlclose(self.xi);
                dlclose(self.x11);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_evdev {
    use std::ffi::{c_int, c_ulong, c_void};
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::{AsRawFd, OwnedFd};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::{HotkeyConfig, HotkeyEvent, KeyCode, Modifiers};

    const O_NONBLOCK: i32 = 0o4000;
    const POLLIN: i16 = 0x0001;
    const EV_KEY: u16 = 1;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct InputEvent {
        tv_sec: isize,
        tv_usec: isize,
        type_: u16,
        code: u16,
        value: i32,
    }

    extern "C" {
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    }

    pub struct EvdevListener {
        fds: Vec<OwnedFd>,
    }

    impl EvdevListener {
        pub fn open() -> Result<Self, String> {
            let mut fds = Vec::new();
            for idx in 0..64 {
                let path = format!("/dev/input/event{idx}");
                if let Ok(file) = OpenOptions::new()
                    .read(true)
                    .custom_flags(O_NONBLOCK)
                    .open(&path)
                {
                    fds.push(OwnedFd::from(file));
                }
            }
            if fds.is_empty() {
                return Err("sem permissão de leitura em /dev/input/event*".to_owned());
            }
            Ok(Self { fds })
        }

        pub fn device_count(&self) -> usize {
            self.fds.len()
        }

        pub fn run(
            self,
            cfg: Arc<Mutex<HotkeyConfig>>,
            stop: Arc<AtomicBool>,
            emit: Arc<dyn Fn(HotkeyEvent) + Send + Sync>,
        ) {
            let mut mods = Modifiers::default();
            let mut pfds: Vec<PollFd> = self
                .fds
                .iter()
                .map(|f| PollFd {
                    fd: f.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                })
                .collect();
            let ev_size = std::mem::size_of::<InputEvent>();

            while !stop.load(Ordering::Relaxed) {
                let rc = unsafe { poll(pfds.as_mut_ptr(), pfds.len() as c_ulong, 50) };
                if rc <= 0 {
                    continue;
                }
                for pfd in &pfds {
                    if (pfd.revents & POLLIN) == 0 {
                        continue;
                    }
                    loop {
                        let mut ev: InputEvent = unsafe { std::mem::zeroed() };
                        let n =
                            unsafe { read(pfd.fd, (&mut ev as *mut InputEvent).cast(), ev_size) };
                        if n != ev_size as isize {
                            break;
                        }
                        if ev.type_ != EV_KEY || ev.value == 2 {
                            continue; // ignore non-key and auto-repeat events
                        }
                        let pressed = ev.value == 1;
                        if let Some(key) = KeyCode::from_evdev(ev.code) {
                            if let Ok(snapshot) = cfg.lock().map(|g| g.clone()) {
                                mods.process_key(key, pressed, &snapshot, &*emit);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod windows_hooks {
    use std::cell::RefCell;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};

    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
        HC_ACTION, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
        WM_KEYUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
        WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    use super::{HotkeyConfig, HotkeyEvent, KeyCode, Modifiers};

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    struct HookCtx {
        cfg: Arc<Mutex<HotkeyConfig>>,
        emit: Arc<dyn Fn(HotkeyEvent) + Send + Sync>,
        mods: Modifiers,
        held_vks: [bool; 256],
    }

    thread_local! {
        static CTX: RefCell<Option<HookCtx>> = const { RefCell::new(None) };
    }

    pub fn post_quit(tid: u32) {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }

    pub fn run(
        cfg: Arc<Mutex<HotkeyConfig>>,
        stop: Arc<AtomicBool>,
        emit: Arc<dyn Fn(HotkeyEvent) + Send + Sync>,
        tid_out: Arc<AtomicU32>,
        ready: Sender<Result<(), String>>,
    ) {
        let tid = unsafe { GetCurrentThreadId() };
        tid_out.store(tid, Ordering::Relaxed);

        CTX.with(|cell| {
            *cell.borrow_mut() = Some(HookCtx {
                cfg,
                emit,
                mods: Modifiers::default(),
                held_vks: [false; 256],
            });
        });

        let module = unsafe { GetModuleHandleW(null_mut()) };
        let kbd_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0) };
        if kbd_hook.is_null() {
            let _ = ready.send(Err("SetWindowsHookExW(WH_KEYBOARD_LL) falhou".to_owned()));
            CTX.with(|cell| {
                *cell.borrow_mut() = None;
            });
            return;
        }
        let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), module, 0) };
        let _ = ready.send(Ok(()));

        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while !stop.load(Ordering::Relaxed) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
            let _ = UnhookWindowsHookEx(kbd_hook);
            if !mouse_hook.is_null() {
                let _ = UnhookWindowsHookEx(mouse_hook);
            }
        }
        CTX.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }

    fn dispatch(key: KeyCode, pressed: bool, vk_dedup: Option<u32>) {
        CTX.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return;
            };
            let Some(ctx) = guard.as_mut() else {
                return;
            };
            if let Some(vk) = vk_dedup {
                if let Some(slot) = ctx.held_vks.get_mut(vk as usize) {
                    if *slot == pressed {
                        return; // ignore OS key auto-repeat
                    }
                    *slot = pressed;
                }
            }
            let Ok(snapshot) = ctx.cfg.try_lock().map(|g| g.clone()) else {
                return;
            };
            ctx.mods.process_key(key, pressed, &snapshot, &*ctx.emit);
        });
    }

    unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            let msg = wparam as u32;
            let pressed = match msg {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let (Some(pressed), Some(key)) = (pressed, KeyCode::from_vk(kb.vkCode)) {
                dispatch(key, pressed, Some(kb.vkCode));
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let ms = &*(lparam as *const MSLLHOOKSTRUCT);
            let msg = wparam as u32;
            let ev = match msg {
                WM_MBUTTONDOWN => Some((KeyCode::MouseMiddle, true)),
                WM_MBUTTONUP => Some((KeyCode::MouseMiddle, false)),
                WM_XBUTTONDOWN | WM_XBUTTONUP => {
                    let xbtn = (ms.mouseData >> 16) as u16;
                    let key = match xbtn {
                        1 => Some(KeyCode::Mouse4),
                        2 => Some(KeyCode::Mouse5),
                        _ => None,
                    };
                    key.map(|k| (k, msg == WM_XBUTTONDOWN))
                }
                _ => None,
            };
            if let Some((key, pressed)) = ev {
                dispatch(key, pressed, None);
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn parses_shortcuts_and_mouse_ptt_keys() {
        assert_eq!(KeyCode::parse("KeyV"), Some(KeyCode::KeyV));
        assert_eq!(KeyCode::parse("Mouse4"), Some(KeyCode::Mouse4));
        assert_eq!(KeyCode::parse("f13"), Some(KeyCode::F13));
        assert_eq!(KeyCode::from_vk(0x56), Some(KeyCode::KeyV));
        assert_eq!(KeyCode::from_vk(0xA2), Some(KeyCode::ControlLeft));
        assert_eq!(KeyCode::from_vk(0x70), Some(KeyCode::F1));

        let mute = Shortcut::parse("Ctrl+Shift+KeyM").expect("mute shortcut");
        assert!(mute.ctrl && mute.shift && !mute.alt);
        assert_eq!(mute.key, KeyCode::KeyM);

        let deafen = Shortcut::parse("Ctrl+Shift+D").expect("deafen shortcut");
        assert_eq!(deafen.key, KeyCode::KeyD);
    }

    #[test]
    fn emits_ptt_and_combo_events_from_key_sequence() {
        let cfg = HotkeyConfig::from_strings("KeyV", "Ctrl+Shift+KeyM", "Ctrl+Shift+KeyD");
        let mut mods = Modifiers::default();
        let events = RefCell::new(Vec::new());
        let emit = |ev: HotkeyEvent| events.borrow_mut().push(ev);

        mods.process_key(KeyCode::KeyV, true, &cfg, &emit);
        mods.process_key(KeyCode::KeyV, true, &cfg, &emit); // duplicate press ignored
        mods.process_key(KeyCode::KeyV, false, &cfg, &emit);

        mods.process_key(KeyCode::ControlLeft, true, &cfg, &emit);
        mods.process_key(KeyCode::ShiftLeft, true, &cfg, &emit);
        mods.process_key(KeyCode::KeyM, true, &cfg, &emit);
        mods.process_key(KeyCode::KeyD, true, &cfg, &emit);
        mods.process_key(KeyCode::ControlLeft, false, &cfg, &emit);
        mods.process_key(KeyCode::ShiftLeft, false, &cfg, &emit);

        assert_eq!(
            *events.borrow(),
            vec![
                HotkeyEvent::PttChanged(true),
                HotkeyEvent::PttChanged(false),
                HotkeyEvent::ToggleMute,
                HotkeyEvent::ToggleDeafen,
            ]
        );
    }

    #[test]
    fn captures_interactive_shortcuts_and_fires_soundpad_hotkeys() {
        let mut cfg = HotkeyConfig::from_strings("KeyV", "Ctrl+Shift+KeyM", "Ctrl+Shift+KeyD");
        cfg.sound_shortcuts = vec![Shortcut::parse("Alt+F1"), Shortcut::parse("Ctrl+Numpad1")];
        let mut mods = Modifiers::default();
        let events = RefCell::new(Vec::new());
        let emit = |ev: HotkeyEvent| events.borrow_mut().push(ev);

        // Fire soundpad shortcut Alt+F1
        mods.process_key(KeyCode::AltLeft, true, &cfg, &emit);
        mods.process_key(KeyCode::F1, true, &cfg, &emit);
        mods.process_key(KeyCode::AltLeft, false, &cfg, &emit);

        // Capture a new mute combo Ctrl+Shift+KeyK
        cfg.capturing = Some(CaptureTarget::MuteShortcut);
        mods.process_key(KeyCode::ControlLeft, true, &cfg, &emit);
        mods.process_key(KeyCode::ShiftLeft, true, &cfg, &emit);
        mods.process_key(KeyCode::KeyK, true, &cfg, &emit);
        // Cancel with Escape
        mods.process_key(KeyCode::Escape, true, &cfg, &emit);

        assert_eq!(
            *events.borrow(),
            vec![
                HotkeyEvent::PlaySound(0),
                HotkeyEvent::Captured {
                    target: CaptureTarget::MuteShortcut,
                    spec: "Ctrl+Shift+KeyK".to_owned(),
                },
                HotkeyEvent::CaptureCancelled,
            ]
        );
    }
}
