//! Wire protocol types matching the CPX Call server (`src/signaling.rs`,
//! `src/rooms.rs`, `src/ice.rs`) and browser peers (`static/room/*.js`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One ICE server entry returned by `GET /api/ice` or `welcome.ice`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IceServer {
    pub urls: IceUrls,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub credential: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum IceUrls {
    One(String),
    Many(Vec<String>),
}

impl IceServer {
    pub fn url_list(&self) -> Vec<&str> {
        match &self.urls {
            IceUrls::One(u) => vec![u.as_str()],
            IceUrls::Many(list) => list.iter().map(String::as_str).collect(),
        }
    }

    pub fn stun_urls(&self) -> Vec<String> {
        self.url_list()
            .into_iter()
            .filter(|u| u.starts_with("stun:"))
            .map(str::to_owned)
            .collect()
    }

    pub fn turn_udp_entries(&self) -> Vec<(String, String, String)> {
        let (Some(user), Some(cred)) = (&self.username, &self.credential) else {
            return Vec::new();
        };
        self.url_list()
            .into_iter()
            .filter(|u| u.starts_with("turn:") && !u.contains("transport=tcp"))
            .map(|u| (u.to_owned(), user.clone(), cred.clone()))
            .collect()
    }
}

/// Messages sent from the CPX Call server over `/ws/{room}`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ServerMessage {
    Welcome {
        id: u64,
        #[serde(default)]
        peers: Vec<u64>,
        #[serde(default)]
        max: Option<u32>,
        #[serde(default)]
        owner: Option<u64>,
        #[serde(default)]
        locked: bool,
        #[serde(default)]
        ice: Vec<IceServer>,
    },
    PeerJoined {
        id: u64,
    },
    PeerLeft {
        id: u64,
    },
    Signal {
        from: u64,
        data: Value,
    },
    Room {
        #[serde(default)]
        owner: Option<u64>,
        #[serde(default)]
        locked: bool,
    },
    Full {
        #[serde(default)]
        max: Option<u32>,
    },
    Busy,
    Locked,
    Kicked,
    Forbidden,
    Closed,
    Replaced,
}

/// Profile announced to every peer in the room.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeerProfile {
    #[serde(default)]
    pub nick: String,
    #[serde(default)]
    pub photo: String,
    #[serde(default, rename = "hwH264")]
    pub hw_h264: bool,
    #[serde(default)]
    pub banner: String,
}

/// Screen sharing state announced to peers (`{ sharing, audio, mode, height, fps }`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareInfo {
    pub sharing: bool,
    #[serde(default)]
    pub audio: bool,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<u32>,
}

/// Voice channel state of a participant (`{ voice: { in, muted } }`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceState {
    #[serde(rename = "in")]
    pub joined: bool,
    #[serde(default)]
    pub muted: bool,
}

/// Live state tracked for each remote participant in a room.
#[derive(Clone, Debug)]
pub struct PeerState {
    pub id: u64,
    pub nick: String,
    pub photo: String,
    pub banner_color: String,
    pub hw_h264: bool,
    pub voice_in: bool,
    pub voice_muted: bool,
    pub speaking: bool,
    pub sharing: bool,
    pub has_audio: bool,
    pub share_info: Option<ShareInfo>,
    pub cam_on: bool,
    pub i_watch: bool,
    pub watches_me: bool,
    pub watching: Vec<u64>,
}

impl PeerState {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            nick: String::new(),
            photo: String::new(),
            banner_color: String::new(),
            hw_h264: false,
            voice_in: false,
            voice_muted: false,
            speaking: false,
            sharing: false,
            has_audio: false,
            share_info: None,
            cam_on: false,
            i_watch: false,
            watches_me: false,
            watching: Vec::new(),
        }
    }

    pub fn display_name(&self) -> String {
        if self.nick.is_empty() {
            format!("Participante {}", self.id)
        } else {
            self.nick.clone()
        }
    }
}

/// One room chat entry (user message or system notice).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatEntry {
    pub author_id: Option<u64>,
    pub author_name: String,
    pub text: String,
    pub system: bool,
}

/// Reason why the room rejected or ended our session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnAwayReason {
    Full(u32),
    Busy,
    Locked,
    Kicked,
    Forbidden,
    Closed,
    Replaced,
}

impl TurnAwayReason {
    pub fn message_pt(self) -> String {
        match self {
            Self::Full(max) => format!("Sala cheia (máximo de {max} pessoas)."),
            Self::Busy => "Servidor cheio no momento. Tente em alguns minutos.".to_owned(),
            Self::Locked => "O dono trancou esta sala: ninguém novo entra agora.".to_owned(),
            Self::Kicked => "Você foi removido da sala pelo dono.".to_owned(),
            Self::Forbidden => {
                "Esta sala pertence a um grupo do qual você não faz parte.".to_owned()
            }
            Self::Closed => "O dono apagou esta sala.".to_owned(),
            Self::Replaced => "Você entrou em outra call em outro dispositivo ou aba.".to_owned(),
        }
    }
}

/// Where a friend is currently online (`GET /api/friends`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct FriendWhere {
    pub nick: String,
    pub room: String,
    #[serde(default)]
    pub secs: u64,
}

/// Helper to build `{ to, data }` signaling envelope.
pub fn relay_envelope(to: u64, data: Value) -> String {
    serde_json::json!({ "to": to, "data": data }).to_string()
}

/// Helper to build presence announcement (`{ presence: { secret, nick } | null }`).
pub fn presence_envelope(secret: Option<(&str, &str)>) -> String {
    match secret {
        Some((sec, nick)) => {
            serde_json::json!({ "presence": { "secret": sec, "nick": nick } }).to_string()
        }
        None => serde_json::json!({ "presence": null }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_welcome_with_ice_servers() {
        let raw = r#"{
            "type": "welcome",
            "id": 3,
            "peers": [1, 2],
            "max": 12,
            "owner": 1,
            "locked": false,
            "ice": [
                {"urls": "stun:stun.l.google.com:19302"},
                {"urls": ["turn:turn.example.com:3478?transport=udp", "turn:turn.example.com:3478?transport=tcp"], "username": "u", "credential": "p"}
            ]
        }"#;
        let msg: ServerMessage = serde_json::from_str(raw).unwrap();
        match msg {
            ServerMessage::Welcome {
                id,
                peers,
                owner,
                ice,
                ..
            } => {
                assert_eq!(id, 3);
                assert_eq!(peers, vec![1, 2]);
                assert_eq!(owner, Some(1));
                assert_eq!(ice[0].stun_urls(), vec!["stun:stun.l.google.com:19302"]);
                assert_eq!(
                    ice[1].turn_udp_entries(),
                    vec![(
                        "turn:turn.example.com:3478?transport=udp".to_owned(),
                        "u".to_owned(),
                        "p".to_owned()
                    )]
                );
            }
            _ => panic!("expected Welcome"),
        }
    }

    #[test]
    fn parses_replaced_and_turn_away_messages() {
        let msg: ServerMessage = serde_json::from_str(r#"{"type":"replaced"}"#).unwrap();
        assert!(matches!(msg, ServerMessage::Replaced));
        assert!(TurnAwayReason::Replaced.message_pt().contains("outra call"));
    }
}
