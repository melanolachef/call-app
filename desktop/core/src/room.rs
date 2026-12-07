//! Threaded WebSocket room client (`ws://` and `wss://`) with automatic
//! exponential-backoff reconnection and full room state tracking.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_pki_types::ServerName;
use serde_json::{json, Value};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::header::{COOKIE, ORIGIN};
use tungstenite::{Error as WsError, Message, WebSocket};
use url::Url;

use crate::http_client::build_tls_config;
use crate::protocol::{
    presence_envelope, relay_envelope, ChatEntry, IceServer, PeerProfile, PeerState, ServerMessage,
    ShareInfo, TurnAwayReason, VoiceState,
};

const RECONNECT_MIN: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Parameters needed to join a CPX Call room.
#[derive(Clone, Debug)]
pub struct RoomJoinParams {
    pub server_url: String,
    pub room_id: String,
    pub owner_key: String,
    pub device_key: String,
    /// Optional signed-in Google account session cookie (`cpx_sessao`).
    pub session_token: Option<String>,
    pub profile: PeerProfile,
    /// `Some(friend_secret)` to announce presence, `None` when invisible.
    pub friend_secret: Option<String>,
}

/// Outbound events emitted by [`RoomClient`] to the UI / WebRTC engine.
#[derive(Clone, Debug)]
pub enum RoomEvent {
    Connected {
        my_id: u64,
        owner: Option<u64>,
        locked: bool,
        max_peers: u32,
        ice: Vec<IceServer>,
        peers: Vec<u64>,
        reconnected: bool,
    },
    Reconnecting {
        attempt: u32,
        retry_in: Duration,
        reason: String,
    },
    TurnedAway(TurnAwayReason),
    PeerJoined(u64),
    PeerLeft(u64),
    PeerUpdated(PeerState),
    /// Raw P2P signal payload from `from` (SDP, ICE, native, watch, etc.).
    Signal {
        from: u64,
        data: Value,
    },
    Chat(ChatEntry),
    Wake {
        from: u64,
        from_name: String,
    },
    Reaction {
        from: u64,
        emoji: String,
    },
    RoomMeta {
        owner: Option<u64>,
        locked: bool,
    },
}

enum RoomCommand {
    SendSignal { to: u64, data: Value },
    BroadcastSignal(Value),
    SendChat(String),
    UpdateProfile(PeerProfile),
    SetVoice(VoiceState),
    SetSharing(ShareInfo),
    SetWatch { to: u64, watch: bool },
    SendWake(u64),
    SendReaction(String),
    SendAdmin(Value),
    SetPresence(Option<String>),
    Leave,
}

/// Live room WebSocket client. Dropping it leaves the room and stops its thread.
pub struct RoomClient {
    tx: Sender<RoomCommand>,
    thread: Option<JoinHandle<()>>,
}

impl RoomClient {
    pub fn connect(
        params: RoomJoinParams,
        on_event: impl FnMut(RoomEvent) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("cpx-room-ws".to_owned())
            .spawn(move || run_room(params, rx, on_event))
            .map_err(|e| format!("não deu para iniciar a conexão da sala: {e}"))?;
        Ok(Self {
            tx,
            thread: Some(thread),
        })
    }

    pub fn send_signal(&self, to: u64, data: Value) {
        let _ = self.tx.send(RoomCommand::SendSignal { to, data });
    }

    pub fn broadcast_signal(&self, data: Value) {
        let _ = self.tx.send(RoomCommand::BroadcastSignal(data));
    }

    pub fn send_chat(&self, text: impl Into<String>) {
        let _ = self.tx.send(RoomCommand::SendChat(text.into()));
    }

    pub fn update_profile(&self, profile: PeerProfile) {
        let _ = self.tx.send(RoomCommand::UpdateProfile(profile));
    }

    pub fn set_voice(&self, state: VoiceState) {
        let _ = self.tx.send(RoomCommand::SetVoice(state));
    }

    pub fn set_sharing(&self, info: ShareInfo) {
        let _ = self.tx.send(RoomCommand::SetSharing(info));
    }

    pub fn set_watch(&self, to: u64, watch: bool) {
        let _ = self.tx.send(RoomCommand::SetWatch { to, watch });
    }

    pub fn send_wake(&self, to: u64) {
        let _ = self.tx.send(RoomCommand::SendWake(to));
    }

    pub fn send_reaction(&self, emoji: impl Into<String>) {
        let _ = self.tx.send(RoomCommand::SendReaction(emoji.into()));
    }

    pub fn send_admin(&self, cmd: Value) {
        let _ = self.tx.send(RoomCommand::SendAdmin(cmd));
    }

    pub fn set_presence(&self, secret: Option<String>) {
        let _ = self.tx.send(RoomCommand::SetPresence(secret));
    }

    pub fn leave(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        let _ = self.tx.send(RoomCommand::Leave);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for RoomClient {
    fn drop(&mut self) {
        self.finish();
    }
}

enum Transport {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Transport {
    fn set_nonblocking(&self, nonblocking: bool) {
        match self {
            Self::Plain(tcp) => {
                let _ = tcp.set_nonblocking(nonblocking);
            }
            Self::Tls(tls) => {
                let _ = tls.sock.set_nonblocking(nonblocking);
            }
        }
    }
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

struct LiveState {
    profile: PeerProfile,
    friend_secret: Option<String>,
    voice: VoiceState,
    sharing: ShareInfo,
    peers: BTreeMap<u64, PeerState>,
    my_id: Option<u64>,
}

fn run_room(
    params: RoomJoinParams,
    rx: Receiver<RoomCommand>,
    mut on_event: impl FnMut(RoomEvent),
) {
    let tls = build_tls_config();
    let mut state = LiveState {
        profile: params.profile.clone(),
        friend_secret: params.friend_secret.clone(),
        voice: VoiceState::default(),
        sharing: ShareInfo::default(),
        peers: BTreeMap::new(),
        my_id: None,
    };
    let mut attempt = 0u32;
    let mut delay = RECONNECT_MIN;
    let mut had_welcome = false;

    loop {
        match connect_ws(&params, &state.profile.nick, &tls) {
            Ok(mut ws) => {
                ws.get_ref().set_nonblocking(true);
                let mut turned_away: Option<TurnAwayReason> = None;
                let mut left = false;

                loop {
                    // 1. Drain outbound commands.
                    while let Ok(cmd) = rx.try_recv() {
                        if handle_command(&mut ws, &mut state, cmd) {
                            left = true;
                            break;
                        }
                    }
                    if left {
                        let _ = ws.close(None);
                        return;
                    }

                    // 2. Drain incoming WebSocket frames.
                    let mut closed = false;
                    loop {
                        match ws.read() {
                            Ok(Message::Text(text)) => {
                                if let Ok(msg) = serde_json::from_str::<ServerMessage>(&text) {
                                    if let Some(reason) = handle_server_msg(
                                        &mut ws,
                                        &mut state,
                                        msg,
                                        &mut had_welcome,
                                        &mut on_event,
                                    ) {
                                        turned_away = Some(reason);
                                    }
                                    if state.my_id.is_some() {
                                        attempt = 0;
                                        delay = RECONNECT_MIN;
                                    }
                                }
                            }
                            Ok(Message::Ping(payload)) => {
                                let _ = ws.send(Message::Pong(payload));
                            }
                            Ok(Message::Close(_)) => {
                                closed = true;
                                break;
                            }
                            Ok(_) => {}
                            Err(WsError::Io(e))
                                if matches!(
                                    e.kind(),
                                    ErrorKind::WouldBlock | ErrorKind::TimedOut
                                ) =>
                            {
                                break;
                            }
                            Err(_) => {
                                closed = true;
                                break;
                            }
                        }
                    }

                    if closed {
                        break;
                    }

                    // Wait briefly for either a command or next socket poll.
                    match rx.recv_timeout(Duration::from_millis(10)) {
                        Ok(cmd) => {
                            if handle_command(&mut ws, &mut state, cmd) {
                                let _ = ws.close(None);
                                return;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            let _ = ws.close(None);
                            return;
                        }
                    }
                }

                // Tear down peers from dropped session.
                let old_peers: Vec<u64> = state.peers.keys().copied().collect();
                state.peers.clear();
                state.my_id = None;
                for id in old_peers {
                    on_event(RoomEvent::PeerLeft(id));
                }

                if let Some(reason) = turned_away {
                    on_event(RoomEvent::TurnedAway(reason));
                    return;
                }
            }
            Err(err) => {
                attempt += 1;
                on_event(RoomEvent::Reconnecting {
                    attempt,
                    retry_in: delay,
                    reason: err,
                });
                if wait_for_reconnect(&rx, delay) {
                    return;
                }
                delay = (delay * 2).min(RECONNECT_MAX);
                continue;
            }
        }

        // Socket closed unexpectedly: schedule reconnect.
        attempt += 1;
        on_event(RoomEvent::Reconnecting {
            attempt,
            retry_in: delay,
            reason: "conexão encerrada".to_owned(),
        });
        if wait_for_reconnect(&rx, delay) {
            return;
        }
        delay = (delay * 2).min(RECONNECT_MAX);
    }
}

/// Sleeps for `delay` while watching for `RoomCommand::Leave`; returns `true`
/// if we should stop reconnecting.
fn wait_for_reconnect(rx: &Receiver<RoomCommand>, delay: Duration) -> bool {
    let deadline = Instant::now() + delay;
    while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(rem.min(Duration::from_millis(50))) {
            Ok(RoomCommand::Leave) | Err(mpsc::RecvTimeoutError::Disconnected) => return true,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    false
}

fn connect_ws(
    params: &RoomJoinParams,
    nick: &str,
    tls: &Arc<ClientConfig>,
) -> Result<WebSocket<Transport>, String> {
    let base = Url::parse(params.server_url.trim_end_matches('/'))
        .map_err(|e| format!("URL do servidor inválida: {e}"))?;
    let is_tls = matches!(base.scheme(), "https" | "wss");
    let ws_scheme = if is_tls { "wss" } else { "ws" };
    let host = base
        .host_str()
        .ok_or_else(|| "URL sem host".to_owned())?
        .to_owned();
    let port = base
        .port_or_known_default()
        .ok_or_else(|| "porta desconhecida".to_owned())?;
    let host_header = match base.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let origin = format!(
        "{}://{}",
        if is_tls { "https" } else { "http" },
        host_header
    );

    let mut ws_url = Url::parse(&format!(
        "{ws_scheme}://{host_header}/ws/{}",
        params.room_id
    ))
    .map_err(|e| format!("URL WebSocket inválida: {e}"))?;
    ws_url
        .query_pairs_mut()
        .append_pair("dono", &params.owner_key)
        .append_pair("aparelho", &params.device_key)
        .append_pair("nick", nick);

    let tcp = TcpStream::connect((host.as_str(), port))
        .map_err(|e| format!("não conectou em {host}:{port}: {e}"))?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));

    let transport = if is_tls {
        let server_name =
            ServerName::try_from(host).map_err(|e| format!("nome TLS inválido: {e}"))?;
        let conn = ClientConnection::new(tls.clone(), server_name)
            .map_err(|e| format!("erro TLS: {e}"))?;
        Transport::Tls(Box::new(StreamOwned::new(conn, tcp)))
    } else {
        Transport::Plain(tcp)
    };

    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("requisição WS: {e}"))?;
    if let Ok(val) = origin.parse() {
        req.headers_mut().insert(ORIGIN, val);
    }
    if let Some(tok) = params
        .session_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if let Ok(val) = format!("cpx_sessao={tok}").parse() {
            req.headers_mut().insert(COOKIE, val);
        }
    }

    let (ws, _) = tungstenite::client::client(req, transport)
        .map_err(|e| format!("handshake WebSocket falhou: {e}"))?;
    Ok(ws)
}

fn send_text(ws: &mut WebSocket<Transport>, text: String) {
    let _ = ws.send(Message::Text(text.into()));
}

fn announce_to_peer(ws: &mut WebSocket<Transport>, state: &LiveState, peer_id: u64) {
    if let Ok(profile) = serde_json::to_value(&state.profile) {
        send_text(ws, relay_envelope(peer_id, profile));
    }
    if state.voice.joined {
        send_text(ws, relay_envelope(peer_id, json!({ "voice": state.voice })));
    }
    if state.sharing.sharing {
        if let Ok(share) = serde_json::to_value(&state.sharing) {
            send_text(ws, relay_envelope(peer_id, share));
        }
    }
}

fn announce_presence(ws: &mut WebSocket<Transport>, state: &LiveState) {
    let payload = match state.friend_secret.as_deref() {
        Some(sec) if !state.profile.nick.is_empty() => {
            presence_envelope(Some((sec, &state.profile.nick)))
        }
        _ => presence_envelope(None),
    };
    send_text(ws, payload);
}

fn handle_command(ws: &mut WebSocket<Transport>, state: &mut LiveState, cmd: RoomCommand) -> bool {
    match cmd {
        RoomCommand::SendSignal { to, data } => {
            send_text(ws, relay_envelope(to, data));
            false
        }
        RoomCommand::BroadcastSignal(data) => {
            for &id in state.peers.keys() {
                send_text(ws, relay_envelope(id, data.clone()));
            }
            false
        }
        RoomCommand::SendChat(text) => {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                for &id in state.peers.keys() {
                    send_text(ws, relay_envelope(id, json!({ "chat": trimmed })));
                }
            }
            false
        }
        RoomCommand::UpdateProfile(profile) => {
            state.profile = profile;
            if let Ok(val) = serde_json::to_value(&state.profile) {
                for &id in state.peers.keys() {
                    send_text(ws, relay_envelope(id, val.clone()));
                }
            }
            announce_presence(ws, state);
            false
        }
        RoomCommand::SetVoice(voice) => {
            state.voice = voice;
            for &id in state.peers.keys() {
                send_text(ws, relay_envelope(id, json!({ "voice": state.voice })));
            }
            false
        }
        RoomCommand::SetSharing(info) => {
            state.sharing = info;
            if let Ok(val) = serde_json::to_value(&state.sharing) {
                for &id in state.peers.keys() {
                    send_text(ws, relay_envelope(id, val.clone()));
                }
            }
            false
        }
        RoomCommand::SetWatch { to, watch } => {
            if let Some(peer) = state.peers.get_mut(&to) {
                peer.i_watch = watch;
            }
            send_text(ws, relay_envelope(to, json!({ "watch": watch })));
            let watching: Vec<u64> = state
                .peers
                .values()
                .filter(|p| p.i_watch && p.sharing)
                .map(|p| p.id)
                .collect();
            for &id in state.peers.keys() {
                send_text(ws, relay_envelope(id, json!({ "watching": watching })));
            }
            false
        }
        RoomCommand::SendWake(to) => {
            send_text(ws, relay_envelope(to, json!({ "wake": true })));
            false
        }
        RoomCommand::SendReaction(emoji) => {
            for &id in state.peers.keys() {
                send_text(ws, relay_envelope(id, json!({ "reaction": emoji })));
            }
            false
        }
        RoomCommand::SendAdmin(cmd) => {
            send_text(ws, json!({ "admin": cmd }).to_string());
            false
        }
        RoomCommand::SetPresence(secret) => {
            state.friend_secret = secret;
            announce_presence(ws, state);
            false
        }
        RoomCommand::Leave => true,
    }
}

fn handle_server_msg(
    ws: &mut WebSocket<Transport>,
    state: &mut LiveState,
    msg: ServerMessage,
    had_welcome: &mut bool,
    on_event: &mut impl FnMut(RoomEvent),
) -> Option<TurnAwayReason> {
    match msg {
        ServerMessage::Welcome {
            id,
            peers,
            max,
            owner,
            locked,
            ice,
        } => {
            let reconnected = *had_welcome;
            *had_welcome = true;
            state.my_id = Some(id);
            announce_presence(ws, state);
            for &pid in &peers {
                state.peers.insert(pid, PeerState::new(pid));
                announce_to_peer(ws, state, pid);
            }
            on_event(RoomEvent::Connected {
                my_id: id,
                owner,
                locked,
                max_peers: max.unwrap_or(12),
                ice,
                peers,
                reconnected,
            });
            None
        }
        ServerMessage::PeerJoined { id } => {
            state.peers.insert(id, PeerState::new(id));
            announce_to_peer(ws, state, id);
            on_event(RoomEvent::PeerJoined(id));
            None
        }
        ServerMessage::PeerLeft { id } => {
            state.peers.remove(&id);
            on_event(RoomEvent::PeerLeft(id));
            None
        }
        ServerMessage::Room { owner, locked } => {
            on_event(RoomEvent::RoomMeta { owner, locked });
            None
        }
        ServerMessage::Signal { from, data } => {
            apply_peer_signal(state, from, &data, on_event);
            on_event(RoomEvent::Signal { from, data });
            None
        }
        ServerMessage::Full { max } => Some(TurnAwayReason::Full(max.unwrap_or(12))),
        ServerMessage::Busy => Some(TurnAwayReason::Busy),
        ServerMessage::Locked => Some(TurnAwayReason::Locked),
        ServerMessage::Kicked => Some(TurnAwayReason::Kicked),
        ServerMessage::Replaced => Some(TurnAwayReason::Replaced),
        ServerMessage::Forbidden => Some(TurnAwayReason::Forbidden),
        ServerMessage::Closed => Some(TurnAwayReason::Closed),
    }
}

fn apply_peer_signal(
    state: &mut LiveState,
    from: u64,
    data: &Value,
    on_event: &mut impl FnMut(RoomEvent),
) {
    let Some(obj) = data.as_object() else {
        return;
    };
    let peer = state
        .peers
        .entry(from)
        .or_insert_with(|| PeerState::new(from));
    let mut updated = false;

    if obj.contains_key("nick") {
        if let Ok(prof) = serde_json::from_value::<PeerProfile>(data.clone()) {
            peer.nick = prof.nick;
            peer.photo = prof.photo;
            peer.hw_h264 = prof.hw_h264;
            peer.banner_color = prof.banner;
            updated = true;
        }
    }
    if let Some(voice) = obj.get("voice") {
        if let Ok(vs) = serde_json::from_value::<VoiceState>(voice.clone()) {
            peer.voice_in = vs.joined;
            peer.voice_muted = vs.muted;
            if !peer.voice_in {
                peer.speaking = false;
            }
            updated = true;
        }
    }
    if obj.contains_key("sharing") {
        if let Ok(info) = serde_json::from_value::<ShareInfo>(data.clone()) {
            peer.sharing = info.sharing;
            peer.has_audio = info.sharing && info.audio;
            peer.share_info = info.sharing.then_some(info);
            if !peer.sharing {
                peer.i_watch = false;
            }
            updated = true;
        }
    }
    if let Some(cam) = obj.get("camera").and_then(Value::as_bool) {
        peer.cam_on = cam;
        updated = true;
    }
    if let Some(watch) = obj.get("watch").and_then(Value::as_bool) {
        peer.watches_me = watch && state.sharing.sharing;
        updated = true;
    }
    if let Some(list) = obj.get("watching").and_then(Value::as_array) {
        peer.watching = list.iter().filter_map(Value::as_u64).take(16).collect();
        updated = true;
    }

    let peer_snapshot = peer.clone();
    let author_name = peer_snapshot.display_name();
    if updated {
        on_event(RoomEvent::PeerUpdated(peer_snapshot));
    }

    if let Some(text) = obj.get("chat").and_then(Value::as_str) {
        let clean = text.trim();
        if !clean.is_empty() {
            on_event(RoomEvent::Chat(ChatEntry {
                author_id: Some(from),
                author_name: author_name.clone(),
                text: clean.to_owned(),
                system: false,
            }));
        }
    }
    if obj.contains_key("wake") {
        on_event(RoomEvent::Wake {
            from,
            from_name: author_name,
        });
    }
    if let Some(emoji) = obj.get("reaction").and_then(Value::as_str) {
        on_event(RoomEvent::Reaction {
            from,
            emoji: emoji.to_owned(),
        });
    }
}
