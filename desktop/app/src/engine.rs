//! Background room + WebRTC + voice + video engine for the native Slint app.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpx_core::{
    ApiClient, AppConfig, ChatEntry, IceServer, PeerProfile, PeerState, RoomClient, RoomEvent,
    RoomJoinParams, ShareInfo, VoiceState,
};
use cpx_rtc::{
    AudioPacket, Frame, FramePusher, MeshConfig, MeshEvent, MeshRtc, NativeReceiver,
    NativeRecvEvent, ShareConfig, ShareSession, SignalEvent, TrackKind, TurnServer, VideoCodec,
};
use cpx_voice::{NoiseMode, VoiceEngine, VoiceEvent};
use serde_json::{json, Value};
use slint::{Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak};

use crate::capture::{fit_dimensions, ScreenCapture};
use crate::video::{render_status_frame, PortableH264Encoder, RgbFrame, VideoDecoder};
use crate::{ChatItem, FriendItem, LiveScreenItem, MainWindow, PeerItem, SavedRoomItem};

/// Commands sent from Slint UI callbacks into the background engine thread.
pub enum AppCommand {
    JoinRoom(String),
    LeaveRoom,
    SendChat(String),
    ToggleVoice,
    ToggleMute,
    ToggleDeafen,
    ToggleShare,
    WatchScreen(u64),
    StopWatching,
    WakePeer(u64),
    SendReaction(String),
    RefreshLobby,
    UpdateConfig(Box<AppConfig>),
    Shutdown,
}

/// Handle held by the Slint UI thread to send commands to the engine.
#[derive(Clone)]
pub struct AppHandle {
    tx: Sender<AppCommand>,
}

impl AppHandle {
    pub fn send(&self, cmd: AppCommand) {
        let _ = self.tx.send(cmd);
    }
}

/// Spawns the background engine thread and returns its command handle.
pub fn start_engine(ui: Weak<MainWindow>, config: AppConfig) -> AppHandle {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("cpx-app-engine".to_owned())
        .spawn(move || run_engine(ui, config, rx));
    AppHandle { tx }
}

struct LocalShareRunner {
    stop: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    session: ShareSession,
}

impl Drop for LocalShareRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct ActiveRoom {
    room_id: String,
    client: RoomClient,
    room_rx: Receiver<RoomEvent>,
    mesh: MeshRtc,
    native_recv: NativeReceiver,
    my_id: Option<u64>,
    owner: Option<u64>,
    max_peers: u32,
    ice: Vec<IceServer>,
    peers: BTreeMap<u64, PeerState>,
    chat: Vec<ChatEntry>,
    status: String,
    voice_joined: bool,
    voice_muted: bool,
    voice_deafened: bool,
    local_speaking: bool,
    voice: Option<VoiceEngine>,
    voice_rx: Option<Receiver<VoiceEvent>>,
    watching_peer: Option<u64>,
    decoder: Option<VideoDecoder>,
    frame_counter: u32,
    fps_window_start: Instant,
    last_video_stats: String,
    local_share: Option<LocalShareRunner>,
    share_rx: Option<Receiver<SignalEvent>>,
}

fn run_engine(ui: Weak<MainWindow>, mut config: AppConfig, rx: Receiver<AppCommand>) {
    refresh_lobby_ui(&ui, &config);
    let mut room: Option<ActiveRoom> = None;

    loop {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                AppCommand::Shutdown => return,
                AppCommand::UpdateConfig(next) => {
                    let prev_nick = config.nick.clone();
                    let prev_noise = config.voice.noise_suppression.clone();
                    config = *next;
                    if let Some(r) = room.as_mut() {
                        if config.nick != prev_nick {
                            r.client.update_profile(profile_from(&config));
                        }
                        if config.voice.noise_suppression != prev_noise {
                            if let Some(v) = r.voice.as_ref() {
                                v.set_noise_mode(parse_noise(&config.voice.noise_suppression));
                            }
                        }
                        let presence = (!config.invisible).then(|| config.friend_secret.clone());
                        r.client.set_presence(presence);
                        push_room_ui(&ui, &config, r);
                    }
                    refresh_lobby_ui(&ui, &config);
                }
                AppCommand::RefreshLobby => refresh_lobby_ui(&ui, &config),
                AppCommand::JoinRoom(raw) => {
                    let room_id = extract_room_id(&raw);
                    if room_id.is_empty() {
                        show_toast(&ui, "Digite um ID ou link de sala válido.");
                        continue;
                    }
                    room = None; // drop previous room cleanly
                    let owner_key = config.owner_key_for(&room_id);
                    config.remember_room(&room_id, &room_id);
                    let _ = config.save(&cpx_core::default_config_path());
                    match open_room(&config, &room_id, owner_key) {
                        Ok(active) => {
                            push_room_ui(&ui, &config, &active);
                            room = Some(active);
                        }
                        Err(err) => show_toast(&ui, &err),
                    }
                }
                AppCommand::LeaveRoom => {
                    room = None;
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_in_room(false);
                            w.set_watching_video(false);
                            w.set_sharing_screen(false);
                            w.set_voice_joined(false);
                            w.set_status_text(SharedString::from("Saiu da sala"));
                        }
                    });
                    refresh_lobby_ui(&ui, &config);
                }
                AppCommand::SendChat(text) => {
                    if let Some(r) = room.as_mut() {
                        let clean = text.trim();
                        if !clean.is_empty() {
                            r.client.send_chat(clean);
                            r.chat.push(ChatEntry {
                                author_id: r.my_id,
                                author_name: display_nick(&config),
                                text: clean.to_owned(),
                                system: false,
                            });
                            if r.chat.len() > 200 {
                                r.chat.remove(0);
                            }
                            push_room_ui(&ui, &config, r);
                        }
                    }
                }
                AppCommand::ToggleVoice => {
                    if let Some(r) = room.as_mut() {
                        if r.voice_joined {
                            r.voice = None;
                            r.voice_rx = None;
                            r.voice_joined = false;
                            r.local_speaking = false;
                            r.client.set_voice(VoiceState {
                                joined: false,
                                muted: false,
                            });
                        } else {
                            start_voice(r, &config);
                        }
                        push_room_ui(&ui, &config, r);
                    }
                }
                AppCommand::ToggleMute => {
                    if let Some(r) = room.as_mut() {
                        if r.voice_joined {
                            r.voice_muted = !r.voice_muted;
                            if let Some(v) = r.voice.as_ref() {
                                v.set_muted(r.voice_muted || r.voice_deafened);
                            }
                            r.client.set_voice(VoiceState {
                                joined: true,
                                muted: r.voice_muted || r.voice_deafened,
                            });
                            push_room_ui(&ui, &config, r);
                        }
                    }
                }
                AppCommand::ToggleDeafen => {
                    if let Some(r) = room.as_mut() {
                        if r.voice_joined {
                            r.voice_deafened = !r.voice_deafened;
                            if let Some(v) = r.voice.as_ref() {
                                v.set_deafened(r.voice_deafened);
                                v.set_muted(r.voice_muted || r.voice_deafened);
                            }
                            r.client.set_voice(VoiceState {
                                joined: true,
                                muted: r.voice_muted || r.voice_deafened,
                            });
                            push_room_ui(&ui, &config, r);
                        }
                    }
                }
                AppCommand::ToggleShare => {
                    if let Some(r) = room.as_mut() {
                        if r.local_share.is_some() {
                            stop_local_share(r);
                        } else if let Err(err) = start_local_share(r, &config) {
                            show_toast(&ui, &err);
                        }
                        push_room_ui(&ui, &config, r);
                    }
                }
                AppCommand::WatchScreen(peer_id) => {
                    if let Some(r) = room.as_mut() {
                        if let Some(old) = r.watching_peer.take() {
                            r.client.set_watch(old, false);
                            r.native_recv.close(old);
                        }
                        r.watching_peer = Some(peer_id);
                        r.decoder = VideoDecoder::new().ok();
                        r.frame_counter = 0;
                        r.fps_window_start = Instant::now();
                        r.last_video_stats.clear();
                        r.client.set_watch(peer_id, true);
                        push_room_ui(&ui, &config, r);
                    }
                }
                AppCommand::StopWatching => {
                    if let Some(r) = room.as_mut() {
                        if let Some(old) = r.watching_peer.take() {
                            r.client.set_watch(old, false);
                            r.native_recv.close(old);
                        }
                        r.decoder = None;
                        r.last_video_stats.clear();
                        push_room_ui(&ui, &config, r);
                    }
                }
                AppCommand::WakePeer(peer_id) => {
                    if let Some(r) = room.as_mut() {
                        r.client.send_wake(peer_id);
                        show_toast(&ui, "Alerta enviado!");
                    }
                }
                AppCommand::SendReaction(emoji) => {
                    if let Some(r) = room.as_mut() {
                        r.client.send_reaction(&emoji);
                        show_toast(&ui, &format!("Você reagiu com {emoji}"));
                    }
                }
            }
        }

        if let Some(r) = room.as_mut() {
            let mut dirty = false;
            dirty |= pump_room_events(r, &ui, &config);
            dirty |= pump_voice_events(r);
            dirty |= pump_share_events(r);
            dirty |= pump_webrtc(r, &ui);
            if dirty {
                push_room_ui(&ui, &config, r);
            }
        }

        let wait = if room.is_some() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(50)
        };
        if let Ok(cmd) = rx.recv_timeout(wait) {
            if matches!(cmd, AppCommand::Shutdown) {
                return;
            }
            // Re-handle on next iteration cleanly via helper? Handle Shutdown fast;
            // push anything else by handling right away.
            handle_delayed_cmd(cmd, &ui, &mut config, &mut room);
        }
    }
}

fn handle_delayed_cmd(
    cmd: AppCommand,
    ui: &Weak<MainWindow>,
    config: &mut AppConfig,
    room: &mut Option<ActiveRoom>,
) {
    match cmd {
        AppCommand::RefreshLobby => refresh_lobby_ui(ui, config),
        AppCommand::SendChat(text) => {
            if let Some(r) = room.as_mut() {
                let clean = text.trim();
                if !clean.is_empty() {
                    r.client.send_chat(clean);
                    r.chat.push(ChatEntry {
                        author_id: r.my_id,
                        author_name: display_nick(config),
                        text: clean.to_owned(),
                        system: false,
                    });
                    push_room_ui(ui, config, r);
                }
            }
        }
        AppCommand::JoinRoom(raw) => {
            let room_id = extract_room_id(&raw);
            if !room_id.is_empty() {
                *room = None;
                let owner_key = config.owner_key_for(&room_id);
                config.remember_room(&room_id, &room_id);
                let _ = config.save(&cpx_core::default_config_path());
                match open_room(config, &room_id, owner_key) {
                    Ok(active) => {
                        push_room_ui(ui, config, &active);
                        *room = Some(active);
                    }
                    Err(err) => show_toast(ui, &err),
                }
            }
        }
        AppCommand::LeaveRoom => {
            *room = None;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_in_room(false);
                    w.set_watching_video(false);
                    w.set_sharing_screen(false);
                    w.set_voice_joined(false);
                }
            });
            refresh_lobby_ui(ui, config);
        }
        AppCommand::ToggleVoice => {
            if let Some(r) = room.as_mut() {
                if r.voice_joined {
                    r.voice = None;
                    r.voice_rx = None;
                    r.voice_joined = false;
                    r.local_speaking = false;
                    r.client.set_voice(VoiceState {
                        joined: false,
                        muted: false,
                    });
                } else {
                    start_voice(r, config);
                }
                push_room_ui(ui, config, r);
            }
        }
        AppCommand::ToggleMute => {
            if let Some(r) = room.as_mut() {
                if r.voice_joined {
                    r.voice_muted = !r.voice_muted;
                    if let Some(v) = r.voice.as_ref() {
                        v.set_muted(r.voice_muted || r.voice_deafened);
                    }
                    r.client.set_voice(VoiceState {
                        joined: true,
                        muted: r.voice_muted || r.voice_deafened,
                    });
                    push_room_ui(ui, config, r);
                }
            }
        }
        AppCommand::ToggleDeafen => {
            if let Some(r) = room.as_mut() {
                if r.voice_joined {
                    r.voice_deafened = !r.voice_deafened;
                    if let Some(v) = r.voice.as_ref() {
                        v.set_deafened(r.voice_deafened);
                        v.set_muted(r.voice_muted || r.voice_deafened);
                    }
                    r.client.set_voice(VoiceState {
                        joined: true,
                        muted: r.voice_muted || r.voice_deafened,
                    });
                    push_room_ui(ui, config, r);
                }
            }
        }
        AppCommand::ToggleShare => {
            if let Some(r) = room.as_mut() {
                if r.local_share.is_some() {
                    stop_local_share(r);
                } else if let Err(err) = start_local_share(r, config) {
                    show_toast(ui, &err);
                }
                push_room_ui(ui, config, r);
            }
        }
        AppCommand::WatchScreen(peer_id) => {
            if let Some(r) = room.as_mut() {
                if let Some(old) = r.watching_peer.take() {
                    r.client.set_watch(old, false);
                    r.native_recv.close(old);
                }
                r.watching_peer = Some(peer_id);
                r.decoder = VideoDecoder::new().ok();
                r.frame_counter = 0;
                r.fps_window_start = Instant::now();
                r.last_video_stats.clear();
                r.client.set_watch(peer_id, true);
                push_room_ui(ui, config, r);
            }
        }
        AppCommand::StopWatching => {
            if let Some(r) = room.as_mut() {
                if let Some(old) = r.watching_peer.take() {
                    r.client.set_watch(old, false);
                    r.native_recv.close(old);
                }
                r.decoder = None;
                r.last_video_stats.clear();
                push_room_ui(ui, config, r);
            }
        }
        AppCommand::WakePeer(peer_id) => {
            if let Some(r) = room.as_mut() {
                r.client.send_wake(peer_id);
                show_toast(ui, "Alerta enviado!");
            }
        }
        AppCommand::SendReaction(emoji) => {
            if let Some(r) = room.as_mut() {
                r.client.send_reaction(&emoji);
                show_toast(ui, &format!("Você reagiu com {emoji}"));
            }
        }
        AppCommand::UpdateConfig(next) => {
            *config = *next;
            if let Some(r) = room.as_mut() {
                r.client.update_profile(profile_from(config));
                push_room_ui(ui, config, r);
            }
            refresh_lobby_ui(ui, config);
        }
        AppCommand::Shutdown => {}
    }
}

fn open_room(config: &AppConfig, room_id: &str, owner_key: String) -> Result<ActiveRoom, String> {
    let (ev_tx, room_rx) = mpsc::channel();
    let params = RoomJoinParams {
        server_url: config.server_url.clone(),
        room_id: room_id.to_owned(),
        owner_key,
        device_key: config.device_key.clone(),
        profile: profile_from(config),
        friend_secret: (!config.invisible).then(|| config.friend_secret.clone()),
    };
    let client = RoomClient::connect(params, move |ev| {
        let _ = ev_tx.send(ev);
    })?;
    Ok(ActiveRoom {
        room_id: room_id.to_owned(),
        client,
        room_rx,
        mesh: MeshRtc::new(MeshConfig::default()),
        native_recv: NativeReceiver::new(None),
        my_id: None,
        owner: None,
        max_peers: 12,
        ice: Vec::new(),
        peers: BTreeMap::new(),
        chat: vec![ChatEntry {
            author_id: None,
            author_name: String::new(),
            text: "Conectando à sala…".to_owned(),
            system: true,
        }],
        status: "Conectando…".to_owned(),
        voice_joined: false,
        voice_muted: false,
        voice_deafened: false,
        local_speaking: false,
        voice: None,
        voice_rx: None,
        watching_peer: None,
        decoder: None,
        frame_counter: 0,
        fps_window_start: Instant::now(),
        last_video_stats: String::new(),
        local_share: None,
        share_rx: None,
    })
}

fn start_voice(room: &mut ActiveRoom, config: &AppConfig) {
    let (vtx, vrx) = mpsc::channel();
    match VoiceEngine::start(
        parse_noise(&config.voice.noise_suppression),
        config.voice.volume,
        move |ev| {
            let _ = vtx.send(ev);
        },
    ) {
        Ok(engine) => {
            room.voice = Some(engine);
            room.voice_rx = Some(vrx);
            room.voice_joined = true;
            room.voice_muted = false;
            room.voice_deafened = false;
            room.client.set_voice(VoiceState {
                joined: true,
                muted: false,
            });
        }
        Err(err) => {
            room.chat.push(ChatEntry {
                author_id: None,
                author_name: String::new(),
                text: format!("Não deu para iniciar a voz: {err}"),
                system: true,
            });
        }
    }
}

fn start_local_share(room: &mut ActiveRoom, config: &AppConfig) -> Result<(), String> {
    let (stx, srx) = mpsc::channel();
    let stun_servers: Vec<String> = room.ice.iter().flat_map(IceServer::stun_urls).collect();
    let turn_servers: Vec<TurnServer> = room
        .ice
        .iter()
        .flat_map(IceServer::turn_udp_entries)
        .map(|(url, username, credential)| TurnServer {
            url,
            username,
            credential,
        })
        .collect();
    let mut capturer = match ScreenCapture::open() {
        Ok(cap) => Some(cap),
        Err(reason) => {
            room.chat.push(ChatEntry {
                author_id: None,
                author_name: String::new(),
                text: format!("Captura de tela indisponível ({reason}); usando quadro de teste."),
                system: true,
            });
            None
        }
    };
    let max_h = config.quality.height.clamp(480, 1080);
    let (width, height) = if let Some(cap) = capturer.as_ref() {
        let (sw, sh) = cap.source_dimensions();
        fit_dimensions(sw, sh, max_h)
    } else {
        (((max_h * 16) / 18) * 2, max_h)
    };
    let fps = config.quality.fps.clamp(15, 60);
    let bitrate =
        ((width as u64 * height as u64 * fps as u64 * 9) / 100).clamp(800_000, 6_000_000) as u32;
    if let Some(cap) = capturer.as_ref() {
        room.chat.push(ChatEntry {
            author_id: None,
            author_name: String::new(),
            text: format!(
                "Compartilhando tela ({} · {}×{} · {} fps).",
                cap.backend_name(),
                width,
                height,
                fps
            ),
            system: true,
        });
    }

    let session = ShareSession::start(
        ShareConfig {
            initial_bitrate: bitrate,
            min_bitrate: 400_000,
            max_bitrate: bitrate,
            enable_audio: false,
            stun_servers,
            turn_servers,
            host_ip: None,
        },
        move |ev| {
            let _ = stx.send(ev);
        },
    )?;

    let pusher: FramePusher = session.frame_pusher();
    let stop = Arc::new(AtomicBool::new(false));
    let keyframe = Arc::new(AtomicBool::new(true));
    let stop_c = stop.clone();
    let kf_c = keyframe.clone();
    let thread = std::thread::Builder::new()
        .name("cpx-native-share-src".to_owned())
        .spawn(move || {
            let Ok(mut enc) =
                PortableH264Encoder::new(width as usize, height as usize, bitrate, fps as f32)
            else {
                return;
            };
            let interval = Duration::from_micros(1_000_000 / fps.max(1) as u64);
            let rtp_step = 90_000 / fps.max(1) as u64;
            let mut tick = 0u64;
            let mut rtp_time = 0u64;
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            while !stop_c.load(Ordering::Relaxed) {
                let start = Instant::now();
                if kf_c.swap(false, Ordering::Relaxed) {
                    enc.force_intra();
                }
                let captured = match capturer.as_mut() {
                    Some(cap) => cap.capture_rgb(width, height, &mut rgb).is_ok(),
                    None => false,
                };
                if !captured {
                    rgb = render_status_frame(width as usize, height as usize, tick);
                }
                if let Ok((data, is_kf)) = enc.encode_rgb(&rgb) {
                    pusher.push(Frame {
                        data: Arc::from(data),
                        keyframe: is_kf,
                        captured: start,
                        rtp_time_90khz: rtp_time,
                    });
                }
                tick += 1;
                rtp_time += rtp_step;
                let elapsed = start.elapsed();
                if elapsed < interval {
                    std::thread::sleep(interval - elapsed);
                }
            }
        })
        .map_err(|e| format!("thread de captura: {e}"))?;

    room.local_share = Some(LocalShareRunner {
        stop,
        keyframe,
        thread: Some(thread),
        session,
    });
    room.share_rx = Some(srx);
    room.client.set_sharing(ShareInfo {
        sharing: true,
        audio: false,
        mode: Some("jogo".to_owned()),
        height: Some(height),
        fps: Some(fps),
    });
    Ok(())
}

fn stop_local_share(room: &mut ActiveRoom) {
    room.local_share = None;
    room.share_rx = None;
    for &id in room.peers.keys() {
        room.client
            .send_signal(id, json!({ "native": { "stop": true } }));
    }
    room.client.set_sharing(ShareInfo::default());
}

fn pump_room_events(room: &mut ActiveRoom, ui: &Weak<MainWindow>, config: &AppConfig) -> bool {
    let mut dirty = false;
    while let Ok(ev) = room.room_rx.try_recv() {
        dirty = true;
        match ev {
            RoomEvent::Connected {
                my_id,
                owner,
                max_peers,
                ice,
                peers,
                reconnected,
                ..
            } => {
                room.my_id = Some(my_id);
                room.owner = owner;
                room.max_peers = max_peers;
                let stun: Vec<String> = ice.iter().flat_map(IceServer::stun_urls).collect();
                let turn: Vec<TurnServer> = ice
                    .iter()
                    .flat_map(IceServer::turn_udp_entries)
                    .map(|(url, username, credential)| TurnServer {
                        url,
                        username,
                        credential,
                    })
                    .collect();
                room.ice = ice;
                room.mesh = MeshRtc::new(MeshConfig {
                    stun_servers: stun,
                    turn_servers: turn,
                    host_ip: None,
                });
                let now = Instant::now();
                for pid in peers {
                    room.peers.insert(pid, PeerState::new(pid));
                    let _ = room.mesh.add_peer(pid, true, now);
                }
                room.status = "Conectado".to_owned();
                room.chat.push(ChatEntry {
                    author_id: None,
                    author_name: String::new(),
                    text: if reconnected {
                        "Reconectado à sala.".to_owned()
                    } else {
                        "Você entrou na sala (app 100% nativo em Rust).".to_owned()
                    },
                    system: true,
                });
                if !room.voice_joined {
                    start_voice(room, config);
                }
            }
            RoomEvent::Reconnecting {
                attempt,
                retry_in,
                reason,
            } => {
                room.status = format!("Reconectando ({attempt}) em {}s…", retry_in.as_secs());
                if attempt == 1 {
                    room.chat.push(ChatEntry {
                        author_id: None,
                        author_name: String::new(),
                        text: format!("Conexão perdida ({reason}). Reconectando…"),
                        system: true,
                    });
                }
            }
            RoomEvent::TurnedAway(reason) => {
                room.status = reason.message_pt();
                show_toast(ui, &room.status);
            }
            RoomEvent::PeerJoined(id) => {
                room.peers.insert(id, PeerState::new(id));
                let _ = room.mesh.add_peer(id, false, Instant::now());
            }
            RoomEvent::PeerLeft(id) => {
                room.peers.remove(&id);
                room.mesh.remove_peer(id);
                room.native_recv.close(id);
                if let Some(v) = room.voice.as_ref() {
                    v.remove_peer(id);
                }
                if let Some(s) = room.local_share.as_ref() {
                    s.session.remove_viewer(id);
                }
                if room.watching_peer == Some(id) {
                    room.watching_peer = None;
                    room.decoder = None;
                }
            }
            RoomEvent::PeerUpdated(peer) => {
                let id = peer.id;
                let was_watching_me = room.peers.get(&id).is_some_and(|p| p.watches_me);
                let now_watching_me = peer.watches_me;
                if room.watching_peer == Some(id) && !peer.sharing {
                    room.watching_peer = None;
                    room.native_recv.close(id);
                    room.decoder = None;
                }
                room.peers.insert(id, peer);
                if let Some(s) = room.local_share.as_ref() {
                    if now_watching_me && !was_watching_me {
                        s.session.add_viewer(id);
                    } else if !now_watching_me && was_watching_me {
                        s.session.remove_viewer(id);
                        room.client
                            .send_signal(id, json!({ "native": { "stop": true } }));
                    }
                }
            }
            RoomEvent::Signal { from, data } => {
                handle_webrtc_signal(room, from, &data);
            }
            RoomEvent::Chat(entry) => {
                room.chat.push(entry);
                if room.chat.len() > 200 {
                    room.chat.remove(0);
                }
            }
            RoomEvent::Wake { from_name, .. } => {
                show_toast(ui, &format!("🔔 {from_name} chamou sua atenção!"));
            }
            RoomEvent::Reaction { from, emoji } => {
                let who = room
                    .peers
                    .get(&from)
                    .map(PeerState::display_name)
                    .unwrap_or_else(|| format!("Participante {from}"));
                show_toast(ui, &format!("{who} reagiu: {emoji}"));
            }
            RoomEvent::RoomMeta { owner, .. } => {
                room.owner = owner;
            }
        }
    }
    dirty
}

fn handle_webrtc_signal(room: &mut ActiveRoom, from: u64, data: &Value) {
    let Some(obj) = data.as_object() else {
        return;
    };
    if let Some(desc) = obj.get("description").and_then(Value::as_object) {
        let kind = desc.get("type").and_then(Value::as_str);
        let sdp = desc.get("sdp").and_then(Value::as_str);
        if let (Some(t), Some(sdp)) = (kind, sdp) {
            match t {
                "offer" => {
                    let _ = room.mesh.accept_offer(from, sdp, Instant::now());
                }
                "answer" => {
                    let _ = room.mesh.accept_answer(from, sdp);
                }
                _ => {}
            }
        }
    } else if let Some(cand) = obj.get("candidate") {
        let line = cand
            .as_str()
            .or_else(|| cand.get("candidate").and_then(Value::as_str));
        if let Some(line) = line {
            room.mesh.add_remote_candidate(from, line);
        }
    } else if let Some(native) = obj.get("native").and_then(Value::as_object) {
        if native.get("stop").and_then(Value::as_bool) == Some(true) {
            room.native_recv.close(from);
            return;
        }
        if let Some(desc) = native.get("description").and_then(Value::as_object) {
            let kind = desc.get("type").and_then(Value::as_str);
            let sdp = desc.get("sdp").and_then(Value::as_str);
            if let (Some("offer"), Some(sdp)) = (kind, sdp) {
                let _ = room.native_recv.accept_offer(from, sdp, Instant::now());
            } else if let (Some("answer"), Some(sdp)) = (kind, sdp) {
                if let Some(s) = room.local_share.as_ref() {
                    s.session.accept_answer(from, sdp.to_owned());
                }
            }
        } else if let Some(cand) = native.get("candidate") {
            let role = native.get("role").and_then(Value::as_str);
            let line = cand
                .as_str()
                .or_else(|| cand.get("candidate").and_then(Value::as_str));
            if let Some(line) = line {
                if role != Some("viewer") {
                    room.native_recv.add_candidate(from, line);
                }
                if role != Some("sender") {
                    if let Some(s) = room.local_share.as_ref() {
                        s.session.add_remote_candidate(from, line.to_owned());
                    }
                }
            }
        }
    }
}

fn pump_voice_events(room: &mut ActiveRoom) -> bool {
    let mut dirty = false;
    let Some(vrx) = room.voice_rx.as_ref() else {
        return false;
    };
    while let Ok(ev) = vrx.try_recv() {
        match ev {
            VoiceEvent::OutboundOpus {
                opus,
                rtp_time_48khz,
            } => {
                let targets: Vec<u64> = room
                    .peers
                    .values()
                    .filter(|p| p.voice_in)
                    .map(|p| p.id)
                    .collect();
                if !targets.is_empty() {
                    room.mesh.send_voice(
                        &AudioPacket {
                            data: opus,
                            captured: Instant::now(),
                            rtp_time_48khz,
                        },
                        &targets,
                    );
                }
            }
            VoiceEvent::LocalSpeaking(speaking) => {
                room.local_speaking = speaking;
                dirty = true;
            }
            VoiceEvent::PeerSpeaking { peer_id, speaking } => {
                if let Some(p) = room.peers.get_mut(&peer_id) {
                    p.speaking = speaking;
                    dirty = true;
                }
            }
        }
    }
    dirty
}

fn pump_share_events(room: &mut ActiveRoom) -> bool {
    let Some(srx) = room.share_rx.as_ref() else {
        return false;
    };
    while let Ok(ev) = srx.try_recv() {
        match ev {
            SignalEvent::Offer { peer_id, sdp } => {
                room.client.send_signal(
                    peer_id,
                    json!({ "native": { "description": { "type": "offer", "sdp": sdp } } }),
                );
            }
            SignalEvent::LocalCandidate {
                peer_id,
                candidate,
                sdp_mid,
                sdp_mline_index,
            } => {
                room.client.send_signal(
                    peer_id,
                    json!({
                        "native": {
                            "role": "sender",
                            "candidate": {
                                "candidate": candidate,
                                "sdpMid": sdp_mid,
                                "sdpMLineIndex": sdp_mline_index,
                            }
                        }
                    }),
                );
            }
            SignalEvent::RequestKeyframe => {
                if let Some(s) = room.local_share.as_ref() {
                    s.keyframe.store(true, Ordering::Relaxed);
                }
            }
            SignalEvent::Unsupported { peer_id } => {
                room.client
                    .send_signal(peer_id, json!({ "native": { "stop": true } }));
            }
            SignalEvent::Connected { .. }
            | SignalEvent::Disconnected { .. }
            | SignalEvent::TargetBitrate(_) => {}
        }
    }
    false
}

fn pump_webrtc(room: &mut ActiveRoom, ui: &Weak<MainWindow>) -> bool {
    let mut dirty = false;
    let now = Instant::now();
    let (mesh_evs, _) = room.mesh.poll(now);
    for ev in mesh_evs {
        match ev {
            MeshEvent::Offer { peer_id, sdp } => {
                room.client.send_signal(
                    peer_id,
                    json!({ "description": { "type": "offer", "sdp": sdp } }),
                );
            }
            MeshEvent::Answer { peer_id, sdp } => {
                room.client.send_signal(
                    peer_id,
                    json!({ "description": { "type": "answer", "sdp": sdp } }),
                );
            }
            MeshEvent::LocalCandidate {
                peer_id,
                candidate,
                sdp_mid,
                sdp_mline_index,
            } => {
                room.client.send_signal(
                    peer_id,
                    json!({
                        "candidate": {
                            "candidate": candidate,
                            "sdpMid": sdp_mid,
                            "sdpMLineIndex": sdp_mline_index,
                        }
                    }),
                );
            }
            MeshEvent::AudioData {
                peer_id,
                track: TrackKind::Voice,
                opus,
                rtp_time_48khz,
            } => {
                if let Some(v) = room.voice.as_ref() {
                    v.push_remote_opus(peer_id, rtp_time_48khz, opus.to_vec());
                }
            }
            MeshEvent::VideoData {
                peer_id,
                track: TrackKind::ScreenVideo,
                codec: VideoCodec::H264,
                data,
                ..
            } if room.watching_peer == Some(peer_id) => {
                dirty |= decode_and_show(room, &data, ui);
            }
            _ => {}
        }
    }

    for ev in room.native_recv.poll(now) {
        match ev {
            NativeRecvEvent::Answer { peer_id, sdp } => {
                room.client.send_signal(
                    peer_id,
                    json!({ "native": { "description": { "type": "answer", "sdp": sdp } } }),
                );
            }
            NativeRecvEvent::VideoFrame { peer_id, data, .. }
                if room.watching_peer == Some(peer_id) =>
            {
                dirty |= decode_and_show(room, &data, ui);
            }
            _ => {}
        }
    }

    dirty
}

fn decode_and_show(room: &mut ActiveRoom, annex_b: &[u8], ui: &Weak<MainWindow>) -> bool {
    let Some(dec) = room.decoder.as_mut() else {
        return false;
    };
    let Some(RgbFrame { width, height, rgb }) = dec.decode(annex_b) else {
        return false;
    };
    room.frame_counter += 1;
    let mut stats_updated = false;
    let elapsed = room.fps_window_start.elapsed();
    if elapsed >= Duration::from_secs(1) {
        let fps = (room.frame_counter as f64 / elapsed.as_secs_f64()).round() as u32;
        room.last_video_stats = format!("{height}p · {fps} fps · H.264 nativo");
        room.frame_counter = 0;
        room.fps_window_start = Instant::now();
        stats_updated = true;
    }

    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
            let dst = buf.make_mut_bytes();
            let n = dst.len().min(rgb.len());
            dst[..n].copy_from_slice(&rgb[..n]);
            w.set_video_frame(Image::from_rgb8(buf));
        }
    });
    stats_updated
}

fn push_room_ui(ui: &Weak<MainWindow>, config: &AppConfig, room: &ActiveRoom) {
    let self_name = display_nick(config);
    let self_initial = first_char(&self_name);
    let sharing_self = room.local_share.is_some();

    let mut peer_items = Vec::with_capacity(room.peers.len() + 1);
    peer_items.push(PeerItem {
        id: room.my_id.unwrap_or(0) as i32,
        name: SharedString::from(&self_name),
        initial: SharedString::from(&self_initial),
        status: SharedString::from(if sharing_self {
            "compartilhando"
        } else if room.voice_joined {
            if room.voice_deafened {
                "na voz · sem som"
            } else if room.voice_muted {
                "na voz · mudo"
            } else {
                "na voz"
            }
        } else {
            "na sala"
        }),
        in_voice: room.voice_joined,
        muted: room.voice_muted || room.voice_deafened,
        speaking: room.local_speaking,
        sharing: sharing_self,
        is_self: true,
        is_owner: room.my_id.is_some() && room.my_id == room.owner,
    });

    let mut live_items = Vec::new();
    if sharing_self {
        live_items.push(LiveScreenItem {
            peer_id: -1,
            label: SharedString::from("Sua tela (nativo)"),
            info: SharedString::from(format!(
                "{}p · {} fps",
                config.quality.height, config.quality.fps
            )),
            watching: false,
        });
    }

    for p in room.peers.values() {
        let name = p.display_name();
        let initial = first_char(&name);
        let status = if p.sharing {
            "compartilhando"
        } else if p.voice_in {
            if p.voice_muted {
                "na voz · mudo"
            } else {
                "na voz"
            }
        } else {
            "na sala"
        };
        peer_items.push(PeerItem {
            id: p.id as i32,
            name: SharedString::from(&name),
            initial: SharedString::from(&initial),
            status: SharedString::from(status),
            in_voice: p.voice_in,
            muted: p.voice_muted,
            speaking: p.speaking,
            sharing: p.sharing,
            is_self: false,
            is_owner: room.owner == Some(p.id),
        });
        if p.sharing {
            let info = p
                .share_info
                .as_ref()
                .map(|si| {
                    let h = si.height.map(|v| format!("{v}p")).unwrap_or_default();
                    let f = si.fps.map(|v| format!("{v} fps")).unwrap_or_default();
                    [h, f]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .unwrap_or_default();
            live_items.push(LiveScreenItem {
                peer_id: p.id as i32,
                label: SharedString::from(format!("Tela de {name}")),
                info: SharedString::from(if info.is_empty() { "ao vivo" } else { &info }),
                watching: room.watching_peer == Some(p.id),
            });
        }
    }

    let chat_items: Vec<ChatItem> = room
        .chat
        .iter()
        .map(|m| ChatItem {
            author: SharedString::from(&m.author_name),
            text: SharedString::from(&m.text),
            system: m.system,
        })
        .collect();

    let room_id = room.room_id.clone();
    let status = room.status.clone();
    let peer_count = (room.peers.len() + 1) as i32;
    let max_peers = room.max_peers as i32;
    let voice_joined = room.voice_joined;
    let voice_muted = room.voice_muted;
    let voice_deafened = room.voice_deafened;
    let watching_id = room.watching_peer.map(|id| id as i32).unwrap_or(-1);
    let watching_label = room
        .watching_peer
        .and_then(|id| room.peers.get(&id))
        .map(PeerState::display_name)
        .unwrap_or_default();
    let watching_stats = room.last_video_stats.clone();

    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_in_room(true);
            w.set_room_id(SharedString::from(room_id));
            w.set_status_text(SharedString::from(status));
            w.set_peer_count(peer_count);
            w.set_max_peers(max_peers);
            w.set_voice_joined(voice_joined);
            w.set_voice_muted(voice_muted);
            w.set_voice_deafened(voice_deafened);
            w.set_sharing_screen(sharing_self);
            w.set_watching_video(watching_id >= 0);
            w.set_watching_peer_id(watching_id);
            w.set_watching_label(SharedString::from(watching_label));
            w.set_watching_stats(SharedString::from(watching_stats));
            w.set_peers(ModelRc::new(VecModel::from(peer_items)));
            w.set_live_screens(ModelRc::new(VecModel::from(live_items)));
            w.set_chat_messages(ModelRc::new(VecModel::from(chat_items)));
        }
    });
}

fn refresh_lobby_ui(ui: &Weak<MainWindow>, config: &AppConfig) {
    let api = ApiClient::new(&config.server_url, &config.device_key);
    let room_ids: Vec<String> = config.saved_rooms.iter().map(|r| r.id.clone()).collect();
    let counts = api.fetch_room_counts(&room_ids).unwrap_or_default();
    let friend_codes: Vec<String> = config.friends.iter().map(|f| f.code.clone()).collect();
    let where_map = api.fetch_friends(&friend_codes).unwrap_or_default();

    let rooms: Vec<SavedRoomItem> = config
        .saved_rooms
        .iter()
        .map(|r| SavedRoomItem {
            id: SharedString::from(&r.id),
            name: SharedString::from(&r.name),
            count: counts.get(&r.id).copied().unwrap_or(0) as i32,
        })
        .collect();
    let friends: Vec<FriendItem> = config
        .friends
        .iter()
        .map(|f| {
            let online = where_map.get(&f.code).and_then(|o| o.as_ref());
            FriendItem {
                code: SharedString::from(cpx_core::format_friend_code(&f.code)),
                label: SharedString::from(
                    online
                        .map(|o| o.nick.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&f.label),
                ),
                online: online.is_some(),
                room: SharedString::from(online.map(|o| o.room.as_str()).unwrap_or("")),
            }
        })
        .collect();

    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_saved_rooms(ModelRc::new(VecModel::from(rooms)));
            w.set_friends(ModelRc::new(VecModel::from(friends)));
        }
    });
}

fn show_toast(ui: &Weak<MainWindow>, message: &str) {
    let text = SharedString::from(message);
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_toast_text(text);
        }
    });
}

fn profile_from(config: &AppConfig) -> PeerProfile {
    PeerProfile {
        nick: display_nick(config),
        photo: String::new(),
        hw_h264: true,
        banner: config.banner_color.clone(),
    }
}

fn display_nick(config: &AppConfig) -> String {
    let n = config.nick.trim();
    if n.is_empty() {
        "Jogador".to_owned()
    } else {
        n.to_owned()
    }
}

fn first_char(name: &str) -> String {
    name.chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string()
}

fn parse_noise(mode: &str) -> NoiseMode {
    match mode {
        "off" => NoiseMode::Off,
        "forte" => NoiseMode::Strong,
        _ => NoiseMode::Light,
    }
}

/// Accepts either a raw room ID (`"teste-nativo"`) or a full URL
/// (`"http://localhost:3001/room/teste-nativo"`).
fn extract_room_id(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    last.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect()
}
