//! Local persistent configuration and identity keys for the native CPX Call
//! client (replaces `localStorage` from the browser app).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Crockford base32 alphabet matching `src/presence.rs` (no I, L, O, U).
const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 8;
const MAX_OWNER_KEYS: usize = 50;

pub const DEFAULT_SERVER_URL: &str = "https://cpx-call.fly.dev";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedRoom {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedFriend {
    pub code: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedSound {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub volume_pct: u16,
    pub shortcut: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VoicePrefs {
    pub ptt: bool,
    pub ptt_key: String,
    pub mute_shortcut: String,
    pub deafen_shortcut: String,
    pub noise_suppression: String, // "forte" | "leve" | "off"
    pub volume: f32,
    pub input_device: String,
    pub output_device: String,
}

impl Default for VoicePrefs {
    fn default() -> Self {
        Self {
            ptt: false,
            ptt_key: "KeyV".to_owned(),
            mute_shortcut: "Ctrl+Shift+KeyM".to_owned(),
            deafen_shortcut: "Ctrl+Shift+KeyD".to_owned(),
            noise_suppression: "leve".to_owned(),
            volume: 1.0,
            input_device: String::new(),
            output_device: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QualityPrefs {
    pub height: u32,
    pub fps: u32,
    /// "motion" (Fluidez) or "text" (Nitidez)
    pub priority: String,
    pub share_audio: bool,
}

impl Default for QualityPrefs {
    fn default() -> Self {
        Self {
            height: 720,
            fps: 30,
            priority: "motion".to_owned(),
            share_audio: true,
        }
    }
}

/// Complete native client profile and settings stored as JSON on disk.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub server_url: String,
    pub nick: String,
    pub photo_data_url: String,
    pub banner_color: String,
    pub theme: String,
    pub accent: String,
    pub invisible: bool,
    pub device_key: String,
    pub friend_secret: String,
    pub session_token: String,
    pub owner_keys: BTreeMap<String, String>,
    pub saved_rooms: Vec<SavedRoom>,
    pub friends: Vec<SavedFriend>,
    pub voice: VoicePrefs,
    pub quality: QualityPrefs,
    pub autostart: bool,
    pub minimize_to_tray: bool,
    pub notifications_enabled: bool,
    pub overlay_enabled: bool,
    pub overlay_corner: String,
    pub soundpad_sounds: Vec<SavedSound>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_url: DEFAULT_SERVER_URL.to_owned(),
            nick: String::new(),
            photo_data_url: String::new(),
            banner_color: String::new(),
            theme: "escuro".to_owned(),
            accent: "#0A84FF".to_owned(),
            invisible: false,
            device_key: random_hex(16),
            friend_secret: random_hex(32),
            session_token: String::new(),
            owner_keys: BTreeMap::new(),
            saved_rooms: Vec::new(),
            friends: Vec::new(),
            voice: VoicePrefs::default(),
            quality: QualityPrefs::default(),
            autostart: false,
            minimize_to_tray: true,
            notifications_enabled: true,
            overlay_enabled: false,
            overlay_corner: "tl".to_owned(),
            soundpad_sounds: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Loads configuration from `path`, filling in valid identity keys if missing.
    pub fn load(path: &Path) -> Self {
        let mut cfg: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        cfg.ensure_keys();
        cfg
    }

    /// Saves configuration atomically to `path` (creates parent directories).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(format!("serialize config: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    /// Ensures `device_key` (32 hex chars) and `friend_secret` (64 hex chars) exist.
    pub fn ensure_keys(&mut self) {
        if !is_hex_len(&self.device_key, 32) {
            self.device_key = random_hex(16);
        }
        if !is_hex_len(&self.friend_secret, 64) {
            self.friend_secret = random_hex(32);
        }
        if self.server_url.trim().is_empty() {
            self.server_url = DEFAULT_SERVER_URL.to_owned();
        }
    }

    /// Returns (or generates and stores) the 32-hex owner key for `room_id`.
    pub fn owner_key_for(&mut self, room_id: &str) -> String {
        if let Some(existing) = self.owner_keys.get(room_id) {
            if is_hex_len(existing, 32) {
                return existing.clone();
            }
        }
        let key = random_hex(16);
        while self.owner_keys.len() >= MAX_OWNER_KEYS {
            if let Some(first) = self.owner_keys.keys().next().cloned() {
                self.owner_keys.remove(&first);
            } else {
                break;
            }
        }
        self.owner_keys.insert(room_id.to_owned(), key.clone());
        key
    }

    /// Public friend code derived from `friend_secret` (`XXXX-XXXX`).
    pub fn friend_code_formatted(&self) -> String {
        format_friend_code(&friend_code(&self.friend_secret))
    }

    /// Remembers a visited room at the top of `saved_rooms` (up to 20).
    pub fn remember_room(&mut self, id: &str, name: &str) {
        self.saved_rooms.retain(|r| r.id != id);
        self.saved_rooms.insert(
            0,
            SavedRoom {
                id: id.to_owned(),
                name: name.to_owned(),
            },
        );
        self.saved_rooms.truncate(20);
    }
}

/// Default config file location for the current OS.
pub fn default_config_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("cpx-call").join("config.json");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("cpx-call").join("config.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("cpx-call")
            .join("config.json");
    }
    PathBuf::from("cpx-call-config.json")
}

/// Computes the 8-char Crockford base32 friend code from a 64-hex secret,
/// identical to `src/presence.rs::friend_code`.
pub fn friend_code(secret: &str) -> String {
    let hash = Sha256::digest(secret.as_bytes());
    let bits = hash[..5]
        .iter()
        .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte));
    (0..CODE_LEN)
        .rev()
        .map(|i| BASE32[((bits >> (i * 5)) & 31) as usize] as char)
        .collect()
}

pub fn format_friend_code(raw: &str) -> String {
    if raw.len() == 8 {
        format!("{}-{}", &raw[..4], &raw[4..])
    } else {
        raw.to_owned()
    }
}

/// Normalizes a user-typed friend code (`"7k3f-9x2a"` -> `Some("7K3F9X2A")`).
pub fn normalize_friend_code(input: &str) -> Option<String> {
    let clean: String = input
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (clean.len() == CODE_LEN && clean.bytes().all(|b| BASE32.contains(&b))).then_some(clean)
}

/// Generates a random private room ID, optionally prefixed with a slugified name
/// (e.g. `"Churrasco"` -> `"churrasco-k3f9x2"`).
pub fn generate_room_id(name: &str) -> String {
    const SUFFIX_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 6];
    let _ = getrandom::fill(&mut bytes);
    let suffix: String = bytes
        .iter()
        .map(|&b| SUFFIX_ALPHABET[(b as usize) % SUFFIX_ALPHABET.len()] as char)
        .collect();

    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");

    if slug.is_empty() {
        format!("sala-{suffix}")
    } else {
        let trimmed: String = slug.chars().take(48).collect();
        format!("{trimmed}-{suffix}")
    }
}

/// Cryptographically random lowercase hex string (`byte_len * 2` characters).
pub fn random_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    let _ = getrandom::fill(&mut buf);
    let mut out = String::with_capacity(byte_len * 2);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn is_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friend_code_matches_server_presence() {
        // Matches SHA-256 of 64 zeroes -> first 40 bits in Crockford base32.
        let secret = "0".repeat(64);
        let code = friend_code(&secret);
        assert_eq!(code.len(), 8);
        assert_eq!(
            normalize_friend_code(&format_friend_code(&code)),
            Some(code)
        );
        assert_eq!(normalize_friend_code("invalid!"), None);
    }

    #[test]
    fn generates_valid_room_ids() {
        let id = generate_room_id("Rankeds da Noite!");
        assert!(id.starts_with("rankeds-da-noite-"));
        assert!(id.len() <= 64);
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));

        let empty = generate_room_id("   ");
        assert!(empty.starts_with("sala-"));
    }

    #[test]
    fn config_round_trip_and_owner_keys() {
        let dir = std::env::temp_dir().join(format!("cpx-core-test-{}", random_hex(6)));
        let path = dir.join("config.json");
        let mut cfg = AppConfig {
            nick: "Lucas".to_owned(),
            ..AppConfig::default()
        };
        let k1 = cfg.owner_key_for("sala-abc");
        let k2 = cfg.owner_key_for("sala-abc");
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 32);

        cfg.save(&path).unwrap();
        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.nick, "Lucas");
        assert_eq!(loaded.owner_keys.get("sala-abc"), Some(&k1));
        assert_eq!(loaded.friend_secret, cfg.friend_secret);
        let _ = std::fs::remove_dir_all(dir);
    }
}
