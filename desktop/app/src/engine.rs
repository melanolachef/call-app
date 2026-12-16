//! Background room + groups + WebRTC + voice + video engine for the native Slint app.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpx_core::{
    default_config_path, AccountFriend, AccountUser, ApiClient, AppConfig, ChatEntry, FriendWhere,
    GroupMemberInfo, GroupSummary, IceServer, PeerProfile, PeerState, RoomClient, RoomEvent,
    RoomJoinParams, SavedFriend, ShareInfo, VoiceState,
};
use cpx_rtc::{
    AudioPacket, AudioPusher, Frame, FramePusher, MeshConfig, MeshEvent, MeshRtc, NativeReceiver,
    NativeRecvEvent, ShareConfig, ShareSession, SignalEvent, TrackKind, TurnServer, VideoCodec,
};
use cpx_voice::{
    list_input_devices, list_output_devices, open_system_audio_monitor_for_pid, synth_tone,
    NoiseMode, OpusStereoEncoder, VoiceEngine, VoiceEvent, FRAME_RTP_TICKS, FRAME_SAMPLES,
};
use serde_json::{json, Value};
use slint::{
    Image, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak,
};

use crate::auth::start_google_login;
use crate::camera::{CameraCapture, CAM_BITRATE, CAM_FPS, CAM_HEIGHT, CAM_WIDTH};
use crate::capture::{
    capture_source_thumbnail, fit_dimensions, list_capture_sources, window_pid_for_source,
    CaptureSource, ScreenCapture,
};
use crate::clipboard::{copy_to_clipboard, read_clipboard_image_png};
use crate::hotkeys::{CaptureTarget, HotkeyConfig, HotkeyEvent, HotkeyService};
use crate::media::{
    decode_data_url_image, decode_image_bytes, encode_avatar_data_url, extract_first_url,
    format_day_label, format_time_hhmm, local_day_number, normalize_unix_secs,
    prepare_image_for_upload, synth_soundpad_clip, DecodedImage,
};
use crate::notify::send_notification;
use crate::overlay::{OverlayCorner, OverlayPerson, OverlayService, OverlayState};
use crate::soundpad::{
    import_wav_file, load_saved_sound_samples, pick_image_file_dialog, pick_wav_file_dialog,
    remove_saved_sound_file, SOUND_MAX_COUNT,
};
use crate::video::{render_status_frame, PortableH264Encoder, RgbFrame, VideoDecoder};
use crate::{
    AudioDeviceItem, CaptureSourceItem, ChatItem, CustomSoundItem, FriendItem, GifPickerItem,
    GroupChannelItem, GroupItem, GroupMemberItem, GroupRoomItem, GroupRoomPersonItem,
    LiveScreenItem, MainWindow, PeerItem, PendingRequestItem, SavedRoomItem,
};

const TOAST_TTL: Duration = Duration::from_millis(3500);
const GROUP_POLL_INTERVAL: Duration = Duration::from_secs(4);
const DM_POLL_INTERVAL: Duration = Duration::from_secs(3);
const LOBBY_POLL_INTERVAL: Duration = Duration::from_secs(15);

/// Editable settings submitted from the Settings screen.
pub struct SettingsUpdate {
    pub nick: String,
    pub server_url: String,
    pub invisible: bool,
    pub noise_mode: String,
    pub master_volume_pct: i32,
    pub height: u32,
    pub fps: u32,
    pub share_audio: bool,
    pub ptt_enabled: bool,
    pub ptt_key: String,
    pub mute_shortcut: String,
    pub deafen_shortcut: String,
}

/// Commands sent from Slint UI callbacks (or global hotkeys) into the engine thread.
pub enum AppCommand {
    JoinRoom(String),
    LeaveRoom,
    SendChat(String),
    ToggleVoice,
    ToggleMute,
    ToggleDeafen,
    ToggleCamera,
    SetPttActive(bool),
    OpenSharePicker,
    StartShareSource {
        source_id: String,
        share_audio: bool,
        height: u32,
        fps: u32,
    },
    StopShare,
    ToggleShareAudioMute,
    ChangeShareQuality {
        height: u32,
        fps: u32,
    },
    WatchScreen(u64),
    StopWatching,
    WakePeer(u64),
    AdjustPeerVolume {
        peer_id: u64,
        delta_pct: i32,
    },
    ToggleRoomLock,
    KickPeer(u64),
    SubmitReportEmail {
        peer_id: u64,
        reason: String,
        note: String,
    },
    CopyReportText {
        peer_id: u64,
        reason: String,
        note: String,
    },
    SendReaction(String),
    PlaySoundpad(String),
    StopSoundpad,
    AddCustomSound,
    DeleteCustomSound(String),
    SetScreenVolume(i32),
    ToggleInvisible,
    SendGroupGif(String),
    PasteGroupImage,
    UploadGroupImageFile,
    SearchGifs(String),
    CopyText {
        text: String,
        label: String,
    },
    RefreshLobby,
    SearchChanged(String),
    StartGoogleLogin,
    GoogleLoginResult(Result<String, String>),
    ApplySessionToken(String),
    SaveAccountUsername(String),
    SignOutAccount,
    RequestAccountFriend(String),
    AcceptAccountFriend(i64),
    RemoveAccountFriend(i64),
    OpenDm(i64),
    CloseDm,
    SendDm(String),
    SelectHome,
    SelectGroup(i64),
    SelectGroupChannel(i64),
    SendGroupChat(String),
    CreateGroup(String),
    JoinInvite(String),
    AddGroupChannel(String),
    AddGroupRoom(String),
    RenameGroup(String),
    PickGroupIcon,
    ClearGroupIcon,
    ReinviteGroup,
    LeaveGroup,
    DeleteGroup,
    RemoveGroupChannel(i64),
    RemoveGroupRoom(String),
    KickGroupMember(i64),
    PickProfilePhoto,
    ClearProfilePhoto,
    SetBannerColor(String),
    SetAppearance {
        theme: String,
        accent: String,
    },
    AddFriend {
        code: String,
        label: String,
    },
    SaveSettings(Box<SettingsUpdate>),
    RefreshAudioDevices,
    SelectInputDevice(String),
    SelectOutputDevice(String),
    SetAutostart(bool),
    SetMinimizeToTray(bool),
    SetNotificationsEnabled(bool),
    SetOverlayEnabled(bool),
    SetOverlayCorner(String),
    BeginHotkeyCapture(String),
    CancelHotkeyCapture,
    ResetDefaultShortcuts,
    HotkeyCaptured {
        target: CaptureTarget,
        spec: String,
    },
    HotkeyCaptureCancelled,
    PlaySoundpadIndex(usize),
    UpdateAvailable {
        version: String,
        url: String,
    },
    ImageCached {
        key: String,
        image: Option<DecodedImage>,
    },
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
    let handle = AppHandle { tx: tx.clone() };
    let _ = std::thread::Builder::new()
        .name("cpx-app-engine".to_owned())
        .spawn(move || run_engine(ui, config, tx, rx));
    handle
}

struct LocalShareRunner {
    stop: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    target_bitrate: Arc<AtomicU32>,
    has_audio: bool,
    audio_muted: Arc<AtomicBool>,
    source: Option<CaptureSource>,
    #[cfg(windows)]
    gpu_sharer: Option<crate::win_gpu_share::Sharer>,
    video_thread: Option<JoinHandle<()>>,
    audio_thread: Option<JoinHandle<()>>,
    session: ShareSession,
}

impl Drop for LocalShareRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(windows)]
        {
            let _ = self.gpu_sharer.take();
        }
        if let Some(t) = self.video_thread.take() {
            let _ = t.join();
        }
        // Do not block on `audio_thread.join()`: `pa_simple_read` on a silent or
        // suspended PipeWire/PulseAudio `.monitor` sink can block indefinitely,
        // which would freeze "Parar tela" and "Sair".
        let _ = self.audio_thread.take();
    }
}

struct LocalCameraRunner {
    stop: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    rx: Receiver<(Frame, RgbFrame)>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for LocalCameraRunner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct ActiveRoom {
    room_id: String,
    room_title: String,
    client: RoomClient,
    room_rx: Receiver<RoomEvent>,
    mesh: MeshRtc,
    native_recv: NativeReceiver,
    my_id: Option<u64>,
    owner: Option<u64>,
    locked: bool,
    max_peers: u32,
    ice: Vec<IceServer>,
    peers: BTreeMap<u64, PeerState>,
    peer_volumes_pct: BTreeMap<u64, i32>,
    chat: Vec<ChatEntry>,
    status: String,
    voice_joined: bool,
    voice_muted: bool,
    voice_deafened: bool,
    ptt_active: bool,
    local_speaking: bool,
    voice: Option<VoiceEngine>,
    voice_rx: Option<Receiver<VoiceEvent>>,
    watching_peer: Option<u64>,
    decoder: Option<VideoDecoder>,
    received_video_frame: bool,
    last_pli_at: Option<Instant>,
    frame_counter: u32,
    fps_window_start: Instant,
    last_video_stats: String,
    local_share: Option<LocalShareRunner>,
    share_rx: Option<Receiver<SignalEvent>>,
    local_cam: Option<LocalCameraRunner>,
    local_cam_frame: Option<Arc<RgbFrame>>,
    cam_watchers: HashSet<u64>,
    cam_decoders: HashMap<u64, VideoDecoder>,
    cam_frames: HashMap<u64, Arc<RgbFrame>>,
    last_cam_ui_push: Instant,
}

struct EngineState {
    config: AppConfig,
    cmd_tx: Sender<AppCommand>,
    overlay: OverlayService,
    room: Option<ActiveRoom>,
    cached_sources: Vec<CaptureSource>,
    account: Option<AccountUser>,
    account_friends: Vec<AccountFriend>,
    pending_received: Vec<AccountUser>,
    pending_sent: Vec<AccountUser>,
    last_room_counts: BTreeMap<String, u32>,
    last_where_map: BTreeMap<String, Option<FriendWhere>>,
    search_query: String,
    active_dm_friend: Option<i64>,
    last_dm_poll: Instant,
    last_lobby_poll: Instant,
    groups: Vec<GroupSummary>,
    active_group_id: Option<i64>,
    active_channel_id: Option<i64>,
    last_group_poll: Instant,
    group_members_cache: BTreeMap<i64, Vec<GroupMemberInfo>>,
    image_cache: HashMap<String, Option<DecodedImage>>,
    image_inflight: HashSet<String>,
    last_mic_meter_push: Instant,
    last_mic_level: u8,
    toast_expires: Option<Instant>,
}

/// Send-safe intermediate chat row converted to `ChatItem` on the Slint UI thread.
struct RawChatItem {
    author: String,
    initial: String,
    text: String,
    time: String,
    day_sep: String,
    grouped: bool,
    link_url: String,
    image: Option<DecodedImage>,
    system: bool,
    is_self: bool,
}

impl RawChatItem {
    fn into_slint(self) -> ChatItem {
        let (has_image, image_data, image_w, image_h) = match self.image {
            Some(img) => {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &img.rgba, img.width, img.height,
                );
                (
                    true,
                    Image::from_rgba8(buf),
                    img.width as i32,
                    img.height as i32,
                )
            }
            None => (false, Image::default(), 0, 0),
        };
        ChatItem {
            author: SharedString::from(self.author),
            initial: SharedString::from(self.initial),
            text: SharedString::from(self.text),
            time: SharedString::from(self.time),
            day_sep: SharedString::from(self.day_sep),
            grouped: self.grouped,
            link_url: SharedString::from(self.link_url),
            has_image,
            image_data,
            image_w,
            image_h,
            system: self.system,
            is_self: self.is_self,
        }
    }
}

struct RawPeerItem {
    id: i32,
    name: String,
    initial: String,
    photo: Option<DecodedImage>,
    cam_frame: Option<Arc<RgbFrame>>,
    status: String,
    in_voice: bool,
    muted: bool,
    speaking: bool,
    sharing: bool,
    is_self: bool,
    is_owner: bool,
    volume_pct: i32,
}

impl RawPeerItem {
    fn into_slint(self) -> PeerItem {
        let (has_photo, photo) = match self.photo {
            Some(img) => {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &img.rgba, img.width, img.height,
                );
                (true, Image::from_rgba8(buf))
            }
            None => (false, Image::default()),
        };
        let (has_cam, cam_frame) = match self.cam_frame {
            Some(frame) => {
                let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(frame.width, frame.height);
                let dst = buf.make_mut_bytes();
                let n = dst.len().min(frame.rgb.len());
                dst[..n].copy_from_slice(&frame.rgb[..n]);
                (true, Image::from_rgb8(buf))
            }
            None => (false, Image::default()),
        };
        PeerItem {
            id: self.id,
            name: SharedString::from(self.name),
            initial: SharedString::from(self.initial),
            has_photo,
            photo,
            has_cam,
            cam_frame,
            status: SharedString::from(self.status),
            in_voice: self.in_voice,
            muted: self.muted,
            speaking: self.speaking,
            sharing: self.sharing,
            is_self: self.is_self,
            is_owner: self.is_owner,
            volume_pct: self.volume_pct,
        }
    }
}

struct RawGroupItem {
    id: i32,
    name: String,
    initial: String,
    icon: Option<DecodedImage>,
    invite: String,
    is_owner: bool,
    members: i32,
    active_count: i32,
}

impl RawGroupItem {
    fn into_slint(self) -> GroupItem {
        let (has_icon, icon_image) = match self.icon {
            Some(img) => {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &img.rgba, img.width, img.height,
                );
                (true, Image::from_rgba8(buf))
            }
            None => (false, Image::default()),
        };
        GroupItem {
            id: self.id,
            name: SharedString::from(self.name),
            initial: SharedString::from(self.initial),
            has_icon,
            icon_image,
            invite: SharedString::from(self.invite),
            is_owner: self.is_owner,
            members: self.members,
            active_count: self.active_count,
        }
    }
}

struct RawGifItem {
    title: String,
    gif_url: String,
    preview: Option<DecodedImage>,
}

impl RawGifItem {
    fn into_slint(self) -> GifPickerItem {
        let (has_preview, preview) = match self.preview {
            Some(img) => {
                let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    &img.rgba, img.width, img.height,
                );
                (true, Image::from_rgba8(buf))
            }
            None => (false, Image::default()),
        };
        GifPickerItem {
            title: SharedString::from(self.title),
            gif_url: SharedString::from(self.gif_url),
            has_preview,
            preview,
        }
    }
}

fn api_client(config: &AppConfig) -> ApiClient {
    let token = (!config.session_token.is_empty()).then_some(config.session_token.as_str());
    ApiClient::with_session(&config.server_url, &config.device_key, token)
}

fn run_engine(
    ui: Weak<MainWindow>,
    config: AppConfig,
    cmd_tx: Sender<AppCommand>,
    rx: Receiver<AppCommand>,
) {
    let hk_tx = cmd_tx.clone();
    let hotkeys = HotkeyService::start(
        HotkeyConfig::from_strings(
            &config.voice.ptt_key,
            &config.voice.mute_shortcut,
            &config.voice.deafen_shortcut,
        ),
        move |ev| {
            let cmd = match ev {
                HotkeyEvent::PttChanged(down) => AppCommand::SetPttActive(down),
                HotkeyEvent::ToggleMute => AppCommand::ToggleMute,
                HotkeyEvent::ToggleDeafen => AppCommand::ToggleDeafen,
                HotkeyEvent::PlaySound(idx) => AppCommand::PlaySoundpadIndex(idx),
                HotkeyEvent::Captured { target, spec } => {
                    AppCommand::HotkeyCaptured { target, spec }
                }
                HotkeyEvent::CaptureCancelled => AppCommand::HotkeyCaptureCancelled,
            };
            let _ = hk_tx.send(cmd);
        },
    );
    {
        let status = SharedString::from(hotkeys.backend_status());
        let ui_c = ui.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = ui_c.upgrade() {
                w.set_hotkey_status(status);
            }
        });
    }

    // Background update check against GitHub Releases (non-blocking).
    {
        let upd_tx = cmd_tx.clone();
        let _ = std::thread::Builder::new()
            .name("cpx-update-check".to_owned())
            .spawn(move || {
                if let Some((version, url)) =
                    crate::desktop_shell::check_for_updates(env!("CARGO_PKG_VERSION"))
                {
                    let _ = upd_tx.send(AppCommand::UpdateAvailable { version, url });
                }
            });
    }

    let now = Instant::now();
    let mut state = EngineState {
        config,
        cmd_tx,
        overlay: OverlayService::start(),
        room: None,
        cached_sources: Vec::new(),
        account: None,
        account_friends: Vec::new(),
        pending_received: Vec::new(),
        pending_sent: Vec::new(),
        last_room_counts: BTreeMap::new(),
        last_where_map: BTreeMap::new(),
        search_query: String::new(),
        active_dm_friend: None,
        last_dm_poll: now,
        last_lobby_poll: now,
        groups: Vec::new(),
        active_group_id: None,
        active_channel_id: None,
        last_group_poll: now,
        group_members_cache: BTreeMap::new(),
        image_cache: HashMap::new(),
        image_inflight: HashSet::new(),
        last_mic_meter_push: now,
        last_mic_level: 0,
        toast_expires: None,
    };

    refresh_lobby_and_groups(&ui, &mut state);
    refresh_audio_devices_ui(&ui, &state.config);
    push_custom_sounds_ui(&ui, &state.config, &hotkeys);
    push_self_profile_ui(&ui, &state.config);

    loop {
        while let Ok(cmd) = rx.try_recv() {
            if !handle_command(cmd, &ui, &mut state, &hotkeys) {
                return;
            }
        }

        // Expire toast cleanly after TOAST_TTL
        if let Some(exp) = state.toast_expires {
            if Instant::now() >= exp {
                state.toast_expires = None;
                let ui_c = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_toast_text(SharedString::new());
                    }
                });
            }
        }

        // Periodically refresh open group messages & voice occupancy
        if state.active_group_id.is_some() && state.last_group_poll.elapsed() >= GROUP_POLL_INTERVAL
        {
            state.last_group_poll = Instant::now();
            refresh_active_group_ui(&ui, &mut state);
        }

        // Periodically refresh open DM conversation
        if state.active_dm_friend.is_some() && state.last_dm_poll.elapsed() >= DM_POLL_INTERVAL {
            state.last_dm_poll = Instant::now();
            refresh_dm_ui(&ui, &mut state);
        }

        // Periodically refresh friends' online/in-call presence while idle on Home
        if state.room.is_none()
            && state.active_group_id.is_none()
            && state.last_lobby_poll.elapsed() >= LOBBY_POLL_INTERVAL
        {
            state.last_lobby_poll = Instant::now();
            refresh_lobby_and_groups(&ui, &mut state);
            refresh_audio_devices_ui(&ui, &state.config);
        }

        let mut turned_away_reason: Option<String> = None;
        if let Some(r) = state.room.as_mut() {
            let mut dirty = false;
            let outcome = pump_room_events(r, &state.config, &ui, &mut state.toast_expires);
            dirty |= outcome.dirty;
            if outcome.turned_away.is_some() {
                turned_away_reason = outcome.turned_away;
            } else {
                dirty |= pump_voice_events(r);
                dirty |= pump_camera_events(r);
                dirty |= pump_share_events(r);
                dirty |= pump_webrtc(r, &ui);
                if dirty {
                    push_room_ui_with_cache(
                        &ui,
                        &state.config,
                        &state.overlay,
                        r,
                        &mut state.image_cache,
                        &mut state.image_inflight,
                        &state.cmd_tx,
                    );
                }
            }
            if state.last_mic_meter_push.elapsed() >= Duration::from_millis(60) {
                state.last_mic_meter_push = Instant::now();
                let lvl = r.voice.as_ref().map_or(0, VoiceEngine::input_level_pct);
                if lvl != state.last_mic_level {
                    state.last_mic_level = lvl;
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_mic_level_pct(i32::from(lvl));
                        }
                    });
                }
            }
        } else if state.last_mic_level != 0 {
            state.last_mic_level = 0;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_mic_level_pct(0);
                }
            });
        }
        if let Some(reason_msg) = turned_away_reason {
            state.room = None;
            state.overlay.update(OverlayState::default());
            close_room_ui(&ui, &reason_msg);
            refresh_lobby_and_groups(&ui, &mut state);
            refresh_audio_devices_ui(&ui, &state.config);
        }

        let wait = if state.room.is_some() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(50)
        };
        if let Ok(cmd) = rx.recv_timeout(wait) {
            if !handle_command(cmd, &ui, &mut state, &hotkeys) {
                return;
            }
        }
    }
}

/// Processes one [`AppCommand`]. Returns `false` when the engine should exit.
fn handle_command(
    cmd: AppCommand,
    ui: &Weak<MainWindow>,
    state: &mut EngineState,
    hotkeys: &HotkeyService,
) -> bool {
    match cmd {
        AppCommand::Shutdown => return false,
        AppCommand::SetAppearance { theme, accent } => {
            state.config.theme = theme;
            state.config.accent = accent;
            let _ = state.config.save(&default_config_path());
        }
        AppCommand::AddFriend { code, label } => {
            state.config.friends.retain(|f| f.code != code);
            state.config.friends.push(SavedFriend { code, label });
            let _ = state.config.save(&default_config_path());
            refresh_lobby_and_groups(ui, state);
            show_toast(ui, &mut state.toast_expires, "Amigo salvo!");
        }
        AppCommand::SaveSettings(upd) => {
            let prev_nick = state.config.nick.clone();
            let prev_noise = state.config.voice.noise_suppression.clone();
            let prev_vol = state.config.voice.volume;

            let clean_nick = upd.nick.trim();
            if !clean_nick.is_empty() {
                state.config.nick = clean_nick.to_owned();
            }
            let clean_url = upd.server_url.trim();
            if !clean_url.is_empty() {
                state.config.server_url = clean_url.to_owned();
            }
            state.config.invisible = upd.invisible;
            state.config.voice.noise_suppression = upd.noise_mode;
            state.config.voice.volume = (upd.master_volume_pct.clamp(20, 200) as f32) / 100.0;
            state.config.quality.height = upd.height;
            state.config.quality.fps = upd.fps;
            state.config.quality.share_audio = upd.share_audio;
            state.config.voice.ptt = upd.ptt_enabled;
            if !upd.ptt_key.trim().is_empty() {
                state.config.voice.ptt_key = upd.ptt_key.trim().to_owned();
            }
            if !upd.mute_shortcut.trim().is_empty() {
                state.config.voice.mute_shortcut = upd.mute_shortcut.trim().to_owned();
            }
            if !upd.deafen_shortcut.trim().is_empty() {
                state.config.voice.deafen_shortcut = upd.deafen_shortcut.trim().to_owned();
            }
            let _ = state.config.save(&default_config_path());

            hotkeys.update(HotkeyConfig::from_strings(
                &state.config.voice.ptt_key,
                &state.config.voice.mute_shortcut,
                &state.config.voice.deafen_shortcut,
            ));
            if state.config.nick != prev_nick {
                let api = api_client(&state.config);
                let nick = display_nick(&state.config);
                let _ = api.update_group_nick(&nick);
                if state.account.is_some() {
                    if let Ok(user) = api.update_me(None, Some(&nick)) {
                        state.account = Some(user);
                    }
                }
            }
            if let Some(r) = state.room.as_mut() {
                if state.config.nick != prev_nick {
                    r.client.update_profile(profile_from(&state.config));
                }
                if state.config.voice.noise_suppression != prev_noise {
                    if let Some(v) = r.voice.as_ref() {
                        v.set_noise_mode(parse_noise(&state.config.voice.noise_suppression));
                    }
                }
                if (state.config.voice.volume - prev_vol).abs() > 0.001 {
                    if let Some(v) = r.voice.as_ref() {
                        v.set_master_volume(state.config.voice.volume);
                    }
                }
                if let Some(v) = r.voice.as_ref() {
                    v.set_ptt_enabled(state.config.voice.ptt);
                    v.set_ptt_pressed(r.ptt_active);
                }
                let presence =
                    (!state.config.invisible).then(|| state.config.friend_secret.clone());
                r.client.set_presence(presence);
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
            refresh_lobby_and_groups(ui, state);
            show_toast(ui, &mut state.toast_expires, "Configurações salvas!");
        }
        AppCommand::RefreshLobby => {
            state.last_lobby_poll = Instant::now();
            refresh_lobby_and_groups(ui, state);
        }
        AppCommand::SearchChanged(q) => {
            state.search_query = q.trim().to_lowercase();
            push_lobby_ui(ui, state);
        }
        AppCommand::StartGoogleLogin => {
            let tx = state.cmd_tx.clone();
            match start_google_login(&state.config.server_url, move |res| {
                let _ = tx.send(AppCommand::GoogleLoginResult(res));
            }) {
                Ok(_) => {
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_google_login_pending(true);
                        }
                    });
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        "Navegador aberto! Conclua o login com sua conta Google.",
                    );
                }
                Err(err) => {
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Não deu para iniciar o login: {err}"),
                    );
                }
            }
        }
        AppCommand::GoogleLoginResult(res) => {
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_google_login_pending(false);
                }
            });
            match res {
                Ok(token) => apply_session_token(ui, state, &token),
                Err(err) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Login não concluído: {err}"),
                ),
            }
        }
        AppCommand::ApplySessionToken(raw) => {
            apply_session_token(ui, state, &raw);
        }
        AppCommand::SaveAccountUsername(raw) => {
            let clean = raw.trim().trim_start_matches('@').to_lowercase();
            if clean.is_empty() {
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    "Digite um @usuário válido (3 a 20 letras/números/_).",
                );
                return true;
            }
            let api = api_client(&state.config);
            match api.update_me(Some(&clean), None) {
                Ok(user) => {
                    let uname = user.username.clone().unwrap_or_default();
                    state.account = Some(user);
                    let ui_c = ui.clone();
                    let u_s = SharedString::from(&uname);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_account_username(u_s.clone());
                            w.set_username_draft(u_s);
                        }
                    });
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Seu @usuário agora é @{uname}!"),
                    );
                }
                Err(e) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Não deu para salvar o @usuário: {e}"),
                ),
            }
        }
        AppCommand::SignOutAccount => {
            let api = api_client(&state.config);
            let _ = api.logout();
            state.config.session_token.clear();
            let _ = state.config.save(&default_config_path());
            state.account = None;
            state.account_friends.clear();
            state.pending_received.clear();
            state.pending_sent.clear();
            state.active_dm_friend = None;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_signed_in(false);
                    w.set_google_login_pending(false);
                    w.set_account_username(SharedString::new());
                    w.set_username_draft(SharedString::new());
                    w.set_dm_open(false);
                    w.set_dm_friend_id(-1);
                }
            });
            refresh_lobby_and_groups(ui, state);
            show_toast(ui, &mut state.toast_expires, "Você saiu da conta Google.");
        }
        AppCommand::RequestAccountFriend(raw) => {
            let clean = raw.trim().trim_start_matches('@').to_lowercase();
            if clean.is_empty() {
                show_toast(ui, &mut state.toast_expires, "Digite o @usuário do amigo.");
                return true;
            }
            let api = api_client(&state.config);
            match api.request_account_friend(&clean) {
                Ok(_) => {
                    refresh_lobby_and_groups(ui, state);
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Pedido enviado para @{clean}!"),
                    );
                }
                Err(e) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Não deu para mandar pedido: {e}"),
                ),
            }
        }
        AppCommand::AcceptAccountFriend(user_id) => {
            let api = api_client(&state.config);
            match api.accept_account_friend(user_id) {
                Ok(()) => {
                    refresh_lobby_and_groups(ui, state);
                    show_toast(ui, &mut state.toast_expires, "Amizade aceita!");
                }
                Err(e) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Erro ao aceitar pedido: {e}"),
                ),
            }
        }
        AppCommand::RemoveAccountFriend(user_id) => {
            let api = api_client(&state.config);
            match api.remove_account_friend(user_id) {
                Ok(()) => {
                    if state.active_dm_friend == Some(user_id) {
                        state.active_dm_friend = None;
                        let ui_c = ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_c.upgrade() {
                                w.set_dm_open(false);
                                w.set_dm_friend_id(-1);
                            }
                        });
                    }
                    refresh_lobby_and_groups(ui, state);
                    show_toast(ui, &mut state.toast_expires, "Pedido/amigo removido.");
                }
                Err(e) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Erro ao remover: {e}"),
                ),
            }
        }
        AppCommand::OpenDm(friend_id) => {
            if let Some(f) = state.account_friends.iter().find(|f| f.id == friend_id) {
                let handle = f
                    .username
                    .as_deref()
                    .filter(|u| !u.is_empty())
                    .map(|u| format!("@{u}"))
                    .unwrap_or_default();
                let name = if !f.nick.trim().is_empty() {
                    f.nick.trim().to_owned()
                } else if !handle.is_empty() {
                    handle.clone()
                } else {
                    "Amigo".to_owned()
                };
                let initial = first_char(&name);
                state.active_dm_friend = Some(friend_id);
                state.last_dm_poll = Instant::now();
                let ui_c = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_dm_friend_id(friend_id as i32);
                        w.set_dm_friend_name(SharedString::from(name));
                        w.set_dm_friend_handle(SharedString::from(handle));
                        w.set_dm_friend_initial(SharedString::from(initial));
                        w.set_dm_messages(ModelRc::new(VecModel::from(Vec::<ChatItem>::new())));
                        w.set_dm_open(true);
                    }
                });
                refresh_dm_ui(ui, state);
                // Clear unread count badge in local friend list
                if let Some(slot) = state.account_friends.iter_mut().find(|f| f.id == friend_id) {
                    slot.nao_lidas = 0;
                }
                push_lobby_ui(ui, state);
            }
        }
        AppCommand::CloseDm => {
            state.active_dm_friend = None;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_dm_open(false);
                    w.set_dm_friend_id(-1);
                }
            });
        }
        AppCommand::SendDm(text) => {
            let clean = text.trim();
            if let (Some(fid), false) = (state.active_dm_friend, clean.is_empty()) {
                let api = api_client(&state.config);
                match api.send_dm(fid, clean) {
                    Ok(_) => {
                        state.last_dm_poll = Instant::now();
                        refresh_dm_ui(ui, state);
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao enviar DM: {e}"),
                    ),
                }
            }
        }
        AppCommand::SelectHome => {
            state.active_group_id = None;
            state.active_channel_id = None;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_active_group_id(-1);
                }
            });
            refresh_lobby_and_groups(ui, state);
        }
        AppCommand::SelectGroup(group_id) => {
            state.active_group_id = Some(group_id);
            state.active_channel_id = state
                .groups
                .iter()
                .find(|g| g.id == group_id)
                .and_then(|g| g.canais.first())
                .map(|c| c.id);
            state.last_group_poll = Instant::now();
            refresh_active_group_ui(ui, state);
        }
        AppCommand::SelectGroupChannel(channel_id) => {
            if state.active_group_id.is_some() {
                state.active_channel_id = (channel_id > 0).then_some(channel_id);
                state.last_group_poll = Instant::now();
                refresh_active_group_ui(ui, state);
            }
        }
        AppCommand::SendGroupChat(text) => {
            let clean = text.trim();
            if let (Some(gid), false) = (state.active_group_id, clean.is_empty()) {
                let api = api_client(&state.config);
                match api.post_group_message(gid, state.active_channel_id, clean) {
                    Ok(_) => refresh_active_group_ui(ui, state),
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao enviar: {e}"),
                    ),
                }
            }
        }
        AppCommand::CreateGroup(name) => {
            let clean = name.trim();
            if clean.is_empty() {
                show_toast(ui, &mut state.toast_expires, "Digite um nome para o grupo.");
                return true;
            }
            let api = api_client(&state.config);
            match api.create_group(clean, &display_nick(&state.config)) {
                Ok(group) => {
                    let gid = group.id;
                    let ch = group.canais.first().map(|c| c.id);
                    refresh_lobby_and_groups(ui, state);
                    state.active_group_id = Some(gid);
                    state.active_channel_id = ch;
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_viewing_room(false);
                        }
                    });
                    refresh_active_group_ui(ui, state);
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Grupo \"{clean}\" criado!"),
                    );
                }
                Err(e) => show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Não deu para criar o grupo: {e}"),
                ),
            }
        }
        AppCommand::JoinInvite(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return true;
            }
            // Detect group invite links (`?convite=XXXX`) vs room links (`/room/ID`) vs raw codes.
            if let Some(code) = extract_group_invite_code(trimmed) {
                let api = api_client(&state.config);
                match api.accept_invite(&code, &display_nick(&state.config)) {
                    Ok(group) => {
                        let gid = group.id;
                        let gname = group.nome.clone();
                        let ch = group.canais.first().map(|c| c.id);
                        refresh_lobby_and_groups(ui, state);
                        state.active_group_id = Some(gid);
                        state.active_channel_id = ch;
                        let ui_c = ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_c.upgrade() {
                                w.set_viewing_room(false);
                            }
                        });
                        refresh_active_group_ui(ui, state);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Você entrou no grupo \"{gname}\"!"),
                        );
                        return true;
                    }
                    Err(e) => {
                        if trimmed.contains("convite=") {
                            show_toast(
                                ui,
                                &mut state.toast_expires,
                                &format!("Convite inválido: {e}"),
                            );
                            return true;
                        }
                        // Otherwise fall through to try joining as a room ID.
                    }
                }
            }
            return handle_command(AppCommand::JoinRoom(trimmed.to_owned()), ui, state, hotkeys);
        }
        AppCommand::AddGroupChannel(name) => {
            let clean = name.trim();
            if let (Some(gid), false) = (state.active_group_id, clean.is_empty()) {
                let api = api_client(&state.config);
                match api.add_group_channel(gid, clean) {
                    Ok(updated) => {
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_active_group_ui(ui, state);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Canal #{clean} criado!"),
                        );
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao criar canal: {e}"),
                    ),
                }
            }
        }
        AppCommand::AddGroupRoom(name) => {
            let clean = name.trim();
            if let (Some(gid), false) = (state.active_group_id, clean.is_empty()) {
                let api = api_client(&state.config);
                match api.add_group_room(gid, clean) {
                    Ok(updated) => {
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_active_group_ui(ui, state);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Sala \"{clean}\" criada!"),
                        );
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao criar sala: {e}"),
                    ),
                }
            }
        }
        AppCommand::RenameGroup(name) => {
            let clean = name.trim();
            if let (Some(gid), false) = (state.active_group_id, clean.is_empty()) {
                let api = api_client(&state.config);
                match api.rename_group(gid, clean) {
                    Ok(updated) => {
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_lobby_and_groups(ui, state);
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Grupo renomeado!");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao renomear grupo: {e}"),
                    ),
                }
            }
        }
        AppCommand::PickGroupIcon => {
            if let Some(gid) = state.active_group_id {
                if let Some(path) = pick_image_file_dialog("Escolher ícone do grupo") {
                    match std::fs::read(&path)
                        .map_err(|e| format!("erro lendo arquivo: {e}"))
                        .and_then(|bytes| encode_avatar_data_url(&bytes, 128))
                    {
                        Ok(data_url) => {
                            let api = api_client(&state.config);
                            match api.set_group_icon(gid, &data_url) {
                                Ok(updated) => {
                                    if let Some(slot) =
                                        state.groups.iter_mut().find(|g| g.id == gid)
                                    {
                                        *slot = updated;
                                    }
                                    refresh_lobby_and_groups(ui, state);
                                    refresh_active_group_ui(ui, state);
                                    show_toast(
                                        ui,
                                        &mut state.toast_expires,
                                        "Ícone do grupo atualizado!",
                                    );
                                }
                                Err(e) => show_toast(
                                    ui,
                                    &mut state.toast_expires,
                                    &format!("Erro ao salvar ícone: {e}"),
                                ),
                            }
                        }
                        Err(e) => show_toast(ui, &mut state.toast_expires, &e),
                    }
                }
            }
        }
        AppCommand::ClearGroupIcon => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.set_group_icon(gid, "") {
                    Ok(updated) => {
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_lobby_and_groups(ui, state);
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Ícone removido.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao remover ícone: {e}"),
                    ),
                }
            }
        }
        AppCommand::ReinviteGroup => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.reinvite_group(gid) {
                    Ok(updated) => {
                        let link = format!(
                            "{}/?convite={}",
                            state.config.server_url.trim_end_matches('/'),
                            updated.convite
                        );
                        let _ = copy_to_clipboard(&link);
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_active_group_ui(ui, state);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            "Novo link de convite gerado e copiado!",
                        );
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao renovar convite: {e}"),
                    ),
                }
            }
        }
        AppCommand::LeaveGroup => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.leave_group(gid) {
                    Ok(()) => {
                        state.active_group_id = None;
                        state.active_channel_id = None;
                        let ui_c = ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_c.upgrade() {
                                w.set_active_group_id(-1);
                            }
                        });
                        refresh_lobby_and_groups(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Você saiu do grupo.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Não deu para sair do grupo: {e}"),
                    ),
                }
            }
        }
        AppCommand::DeleteGroup => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.delete_group(gid) {
                    Ok(()) => {
                        state.active_group_id = None;
                        state.active_channel_id = None;
                        let ui_c = ui.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ui_c.upgrade() {
                                w.set_active_group_id(-1);
                            }
                        });
                        refresh_lobby_and_groups(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Grupo apagado.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Não deu para apagar o grupo: {e}"),
                    ),
                }
            }
        }
        AppCommand::RemoveGroupChannel(cid) => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.remove_group_channel(gid, cid) {
                    Ok(updated) => {
                        if state.active_channel_id == Some(cid) {
                            state.active_channel_id = updated.canais.first().map(|c| c.id);
                        }
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Canal removido.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao remover canal: {e}"),
                    ),
                }
            }
        }
        AppCommand::RemoveGroupRoom(rid) => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.remove_group_room(gid, &rid) {
                    Ok(updated) => {
                        if let Some(slot) = state.groups.iter_mut().find(|g| g.id == gid) {
                            *slot = updated;
                        }
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Sala de voz removida.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao remover sala: {e}"),
                    ),
                }
            }
        }
        AppCommand::KickGroupMember(mid) => {
            if let Some(gid) = state.active_group_id {
                let api = api_client(&state.config);
                match api.kick_group_member(gid, mid) {
                    Ok(()) => {
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Membro removido do grupo.");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao remover membro: {e}"),
                    ),
                }
            }
        }
        AppCommand::PickProfilePhoto => {
            if let Some(path) = pick_image_file_dialog("Escolher foto de perfil") {
                match std::fs::read(&path)
                    .map_err(|e| format!("erro lendo imagem: {e}"))
                    .and_then(|bytes| encode_avatar_data_url(&bytes, 160))
                {
                    Ok(data_url) => {
                        state.config.photo_data_url = data_url;
                        let _ = state.config.save(&default_config_path());
                        push_self_profile_ui(ui, &state.config);
                        if let Some(r) = state.room.as_ref() {
                            r.client.update_profile(profile_from(&state.config));
                            push_room_ui(ui, &state.config, &state.overlay, r);
                        }
                        show_toast(ui, &mut state.toast_expires, "Foto de perfil atualizada!");
                    }
                    Err(e) => show_toast(ui, &mut state.toast_expires, &e),
                }
            }
        }
        AppCommand::ClearProfilePhoto => {
            state.config.photo_data_url.clear();
            let _ = state.config.save(&default_config_path());
            push_self_profile_ui(ui, &state.config);
            if let Some(r) = state.room.as_ref() {
                r.client.update_profile(profile_from(&state.config));
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
            show_toast(ui, &mut state.toast_expires, "Foto de perfil removida.");
        }
        AppCommand::SetBannerColor(hex) => {
            state.config.banner_color = hex;
            let _ = state.config.save(&default_config_path());
            push_self_profile_ui(ui, &state.config);
            if let Some(r) = state.room.as_ref() {
                r.client.update_profile(profile_from(&state.config));
            }
        }
        AppCommand::JoinRoom(raw) => {
            let room_id = extract_room_id(&raw);
            if room_id.is_empty() {
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    "Digite um ID ou link de sala válido.",
                );
                return true;
            }
            state.room = None;
            let owner_key = state.config.owner_key_for(&room_id);
            if !room_id.starts_with("g-") {
                state.config.remember_room(&room_id, &room_id);
                let _ = state.config.save(&cpx_core::default_config_path());
            }
            match open_room(
                &state.config,
                &room_id,
                resolve_room_title(state, &room_id),
                owner_key,
            ) {
                Ok(active) => {
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_viewing_room(true);
                            w.set_unread_chat_count(0);
                        }
                    });
                    push_room_ui(ui, &state.config, &state.overlay, &active);
                    state.room = Some(active);
                }
                Err(err) => show_toast(ui, &mut state.toast_expires, &err),
            }
        }
        AppCommand::LeaveRoom => {
            if let Some(r) = state.room.as_ref() {
                if let Some(v) = r.voice.as_ref() {
                    v.play_local_cue(synth_tone(340.0, 65, 0.14), 1.0);
                }
            }
            state.room = None;
            state.overlay.update(OverlayState::default());
            close_room_ui(ui, "Saiu da sala");
            refresh_lobby_and_groups(ui, state);
        }
        AppCommand::SendChat(text) => {
            if let Some(r) = state.room.as_mut() {
                let clean = text.trim();
                if !clean.is_empty() {
                    r.client.send_chat(clean);
                    r.chat.push(ChatEntry {
                        author_id: r.my_id,
                        author_name: display_nick(&state.config),
                        text: clean.to_owned(),
                        system: false,
                    });
                    if r.chat.len() > 200 {
                        r.chat.remove(0);
                    }
                    push_room_ui_with_cache(
                        ui,
                        &state.config,
                        &state.overlay,
                        r,
                        &mut state.image_cache,
                        &mut state.image_inflight,
                        &state.cmd_tx,
                    );
                }
            }
        }
        AppCommand::ToggleVoice => {
            if let Some(r) = state.room.as_mut() {
                if r.voice_joined {
                    r.voice = None;
                    r.voice_rx = None;
                    r.voice_joined = false;
                    r.ptt_active = false;
                    r.local_speaking = false;
                    r.client.set_voice(VoiceState {
                        joined: false,
                        muted: false,
                    });
                } else {
                    start_voice(r, &state.config);
                }
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
        }
        AppCommand::ToggleMute => {
            if let Some(r) = state.room.as_mut() {
                if r.voice_joined {
                    r.voice_muted = !r.voice_muted;
                    if let Some(v) = r.voice.as_ref() {
                        v.set_muted(r.voice_muted || r.voice_deafened);
                        let freq = if r.voice_muted { 360.0 } else { 540.0 };
                        v.play_local_cue(synth_tone(freq, 55, 0.14), 1.0);
                    }
                    r.client.set_voice(VoiceState {
                        joined: true,
                        muted: r.voice_muted || r.voice_deafened,
                    });
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::ToggleDeafen => {
            if let Some(r) = state.room.as_mut() {
                if r.voice_joined {
                    r.voice_deafened = !r.voice_deafened;
                    if let Some(v) = r.voice.as_ref() {
                        v.set_deafened(r.voice_deafened);
                        v.set_muted(r.voice_muted || r.voice_deafened);
                        if !r.voice_deafened {
                            v.play_local_cue(synth_tone(540.0, 55, 0.14), 1.0);
                        }
                    }
                    r.client.set_voice(VoiceState {
                        joined: true,
                        muted: r.voice_muted || r.voice_deafened,
                    });
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::ToggleCamera => {
            if let Some(r) = state.room.as_mut() {
                if r.local_cam.is_some() {
                    r.local_cam = None;
                    r.local_cam_frame = None;
                    r.client.broadcast_signal(json!({ "camera": false }));
                    push_room_ui(ui, &state.config, &state.overlay, r);
                } else {
                    match start_local_camera() {
                        Ok(cam) => {
                            r.local_cam = Some(cam);
                            r.client.broadcast_signal(json!({ "camera": true }));
                            show_toast(ui, &mut state.toast_expires, "Câmera ligada.");
                            push_room_ui(ui, &state.config, &state.overlay, r);
                        }
                        Err(err) => {
                            show_toast(ui, &mut state.toast_expires, &err);
                        }
                    }
                }
            }
        }
        AppCommand::SetPttActive(down) => {
            if let Some(r) = state.room.as_mut() {
                r.ptt_active = down;
                if let Some(v) = r.voice.as_ref() {
                    v.set_ptt_pressed(down);
                }
                if state.config.voice.ptt && r.voice_joined {
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::OpenSharePicker => {
            state.cached_sources = list_capture_sources();
            let sources_snapshot = state.cached_sources.clone();
            let initial_meta: Vec<(String, String, String, bool)> = sources_snapshot
                .iter()
                .map(|s| {
                    (
                        s.id.clone(),
                        s.label.clone(),
                        s.detail.clone(),
                        s.is_window(),
                    )
                })
                .collect();

            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    let build = |m: &(String, String, String, bool)| CaptureSourceItem {
                        id: SharedString::from(&m.0),
                        label: SharedString::from(&m.1),
                        detail: SharedString::from(&m.2),
                        is_window: m.3,
                        has_thumbnail: false,
                        thumbnail: Image::default(),
                    };
                    let all_items: Vec<CaptureSourceItem> =
                        initial_meta.iter().map(build).collect();
                    let screen_items: Vec<CaptureSourceItem> =
                        initial_meta.iter().filter(|m| !m.3).map(build).collect();
                    let window_items: Vec<CaptureSourceItem> =
                        initial_meta.iter().filter(|m| m.3).map(build).collect();
                    w.set_capture_sources(ModelRc::new(VecModel::from(all_items)));
                    w.set_screen_sources(ModelRc::new(VecModel::from(screen_items)));
                    w.set_window_sources(ModelRc::new(VecModel::from(window_items)));
                    w.set_share_picker_open(true);
                }
            });

            // Capture real 16:9 preview thumbnails asynchronously on a helper
            // thread so the Share Picker opens instantaneously with zero lag.
            let ui_thumbs = ui.clone();
            let _ = std::thread::Builder::new()
                .name("cpx-share-thumbs".to_owned())
                .spawn(move || {
                    struct RawSourceThumb {
                        id: String,
                        label: String,
                        detail: String,
                        is_window: bool,
                        thumb: Option<(u32, u32, Vec<u8>)>,
                    }
                    let mut captured: Vec<RawSourceThumb> =
                        Vec::with_capacity(sources_snapshot.len());
                    let mut budget = 14usize;
                    for src in &sources_snapshot {
                        let thumb = if budget > 0 {
                            budget -= 1;
                            capture_source_thumbnail(src, 256, 144)
                        } else {
                            None
                        };
                        captured.push(RawSourceThumb {
                            id: src.id.clone(),
                            label: src.label.clone(),
                            detail: src.detail.clone(),
                            is_window: src.is_window(),
                            thumb,
                        });
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_thumbs.upgrade() {
                            if !w.get_share_picker_open() {
                                return;
                            }
                            let to_item = |raw: &RawSourceThumb| {
                                let (has_thumbnail, thumbnail) =
                                    if let Some((tw, th, ref rgb)) = raw.thumb {
                                        let buf = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
                                            rgb, tw, th,
                                        );
                                        (true, Image::from_rgb8(buf))
                                    } else {
                                        (false, Image::default())
                                    };
                                CaptureSourceItem {
                                    id: SharedString::from(&raw.id),
                                    label: SharedString::from(&raw.label),
                                    detail: SharedString::from(&raw.detail),
                                    is_window: raw.is_window,
                                    has_thumbnail,
                                    thumbnail,
                                }
                            };
                            let all_items: Vec<CaptureSourceItem> =
                                captured.iter().map(to_item).collect();
                            let screen_items: Vec<CaptureSourceItem> = captured
                                .iter()
                                .filter(|r| !r.is_window)
                                .map(to_item)
                                .collect();
                            let window_items: Vec<CaptureSourceItem> = captured
                                .iter()
                                .filter(|r| r.is_window)
                                .map(to_item)
                                .collect();
                            w.set_capture_sources(ModelRc::new(VecModel::from(all_items)));
                            w.set_screen_sources(ModelRc::new(VecModel::from(screen_items)));
                            w.set_window_sources(ModelRc::new(VecModel::from(window_items)));
                        }
                    });
                });
        }
        AppCommand::StartShareSource {
            source_id,
            share_audio,
            height,
            fps,
        } => {
            if let Some(r) = state.room.as_mut() {
                state.config.quality.share_audio = share_audio;
                state.config.quality.height = height;
                state.config.quality.fps = fps;
                let _ = state.config.save(&default_config_path());
                let selected = state
                    .cached_sources
                    .iter()
                    .find(|s| s.id == source_id)
                    .cloned()
                    .or_else(|| list_capture_sources().into_iter().next());
                if r.local_share.is_some() {
                    stop_local_share(r);
                }
                if let Err(err) =
                    start_local_share(r, &state.config, selected.as_ref(), share_audio)
                {
                    show_toast(ui, &mut state.toast_expires, &err);
                }
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
        }
        AppCommand::StopShare => {
            if let Some(r) = state.room.as_mut() {
                if r.local_share.is_some() {
                    stop_local_share(r);
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::ToggleShareAudioMute => {
            if let Some(r) = state.room.as_mut() {
                if let Some(s) = r.local_share.as_ref() {
                    if s.has_audio {
                        let next = !s.audio_muted.load(Ordering::Relaxed);
                        s.audio_muted.store(next, Ordering::Relaxed);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            if next {
                                "Som da tela mutado para quem assiste."
                            } else {
                                "Som da tela ligado novamente."
                            },
                        );
                        push_room_ui(ui, &state.config, &state.overlay, r);
                    }
                }
            }
        }
        AppCommand::ChangeShareQuality { height, fps } => {
            if let Some(r) = state.room.as_mut() {
                if let Some(old) = r.local_share.as_ref() {
                    let prev_source = old.source.clone();
                    let want_audio = old.has_audio;
                    state.config.quality.height = height.clamp(480, 1440);
                    state.config.quality.fps = fps.clamp(15, 60);
                    let _ = state.config.save(&default_config_path());
                    let ui_c = ui.clone();
                    let h = state.config.quality.height as i32;
                    let f = state.config.quality.fps as i32;
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            w.set_share_height(h);
                            w.set_share_fps(f);
                        }
                    });
                    stop_local_share(r);
                    if let Err(err) =
                        start_local_share(r, &state.config, prev_source.as_ref(), want_audio)
                    {
                        show_toast(ui, &mut state.toast_expires, &err);
                    } else {
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Qualidade alterada para {h}p · {f} fps."),
                        );
                    }
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::WatchScreen(peer_id) => {
            if let Some(r) = state.room.as_mut() {
                if let Some(old) = r.watching_peer.take() {
                    r.client.set_watch(old, false);
                    r.native_recv.close(old);
                }
                if let Some(v) = r.voice.as_ref() {
                    v.clear_screen_audio();
                }
                r.watching_peer = Some(peer_id);
                r.decoder = VideoDecoder::new().ok();
                r.received_video_frame = false;
                r.last_pli_at = Some(Instant::now());
                r.frame_counter = 0;
                r.fps_window_start = Instant::now();
                let connected = r.mesh.is_connected(peer_id) || r.native_recv.is_connected(peer_id);
                r.last_video_stats = if connected {
                    "Aguardando vídeo…".to_owned()
                } else {
                    "Conectando P2P…".to_owned()
                };
                r.client.set_watch(peer_id, true);
                r.mesh.request_screen_keyframe(peer_id);
                r.native_recv.request_keyframe(peer_id);
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
        }
        AppCommand::StopWatching => {
            if let Some(r) = state.room.as_mut() {
                if let Some(old) = r.watching_peer.take() {
                    r.client.set_watch(old, false);
                    r.native_recv.close(old);
                }
                if let Some(v) = r.voice.as_ref() {
                    v.clear_screen_audio();
                }
                r.decoder = None;
                r.received_video_frame = false;
                r.last_pli_at = None;
                r.last_video_stats.clear();
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
        }
        AppCommand::WakePeer(peer_id) => {
            if let Some(r) = state.room.as_mut() {
                r.client.send_wake(peer_id);
                show_toast(ui, &mut state.toast_expires, "Alerta enviado!");
            }
        }
        AppCommand::AdjustPeerVolume { peer_id, delta_pct } => {
            if let Some(r) = state.room.as_mut() {
                let entry = r.peer_volumes_pct.entry(peer_id).or_insert(100);
                *entry = (*entry + delta_pct).clamp(0, 200);
                let pct = *entry;
                if let Some(v) = r.voice.as_ref() {
                    v.set_peer_gain(peer_id, (pct as f32) / 100.0);
                }
                push_room_ui(ui, &state.config, &state.overlay, r);
            }
        }
        AppCommand::ToggleRoomLock => {
            if let Some(r) = state.room.as_mut() {
                if r.my_id.is_some() && r.my_id == r.owner {
                    let next = !r.locked;
                    r.client.send_admin(json!({ "lock": next }));
                    r.locked = next;
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        if next {
                            "Sala trancada — ninguém novo pode entrar agora."
                        } else {
                            "Sala destrancada."
                        },
                    );
                    push_room_ui(ui, &state.config, &state.overlay, r);
                }
            }
        }
        AppCommand::KickPeer(peer_id) => {
            if let Some(r) = state.room.as_mut() {
                if r.my_id.is_some() && r.my_id == r.owner {
                    let who = r
                        .peers
                        .get(&peer_id)
                        .map(PeerState::display_name)
                        .unwrap_or_else(|| format!("Participante {peer_id}"));
                    r.client.send_admin(json!({ "kick": peer_id }));
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("{who} foi removido da sala."),
                    );
                }
            }
        }
        AppCommand::SubmitReportEmail {
            peer_id,
            reason,
            note,
        } => {
            if let Some(r) = state.room.as_ref() {
                let body = build_report_body(
                    &state.config,
                    state.account.as_ref(),
                    r,
                    peer_id,
                    &reason,
                    &note,
                );
                let who = r
                    .peers
                    .get(&peer_id)
                    .map(PeerState::display_name)
                    .unwrap_or_else(|| format!("Participante {peer_id}"));
                let subject = format!("Denúncia no CPX Call: {who}");
                let mailto = format!(
                    "mailto:cpxcallcontato@gmail.com?subject={}&body={}",
                    url_encode_query(&subject),
                    url_encode_query(&body)
                );
                if crate::auth::open_in_browser(&mailto).is_ok() {
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        "Abrimos seu e-mail com a denúncia. Se preferir, use Copiar texto.",
                    );
                } else {
                    let _ = copy_to_clipboard(&format!("Para: cpxcallcontato@gmail.com\n\n{body}"));
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        "Texto da denúncia copiado! Mande para cpxcallcontato@gmail.com.",
                    );
                }
            }
        }
        AppCommand::CopyReportText {
            peer_id,
            reason,
            note,
        } => {
            if let Some(r) = state.room.as_ref() {
                let body = build_report_body(
                    &state.config,
                    state.account.as_ref(),
                    r,
                    peer_id,
                    &reason,
                    &note,
                );
                let full = format!("Para: cpxcallcontato@gmail.com\n\n{body}");
                let _ = copy_to_clipboard(&full);
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    "Texto copiado! Mande para cpxcallcontato@gmail.com.",
                );
            }
        }
        AppCommand::SendReaction(emoji) => {
            if let Some(r) = state.room.as_mut() {
                r.client.send_reaction(&emoji);
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Você reagiu com {emoji}"),
                );
            }
        }
        AppCommand::PlaySoundpad(id) => {
            play_soundpad_by_id(ui, state, &id);
        }
        AppCommand::StopSoundpad => {
            if let Some(r) = state.room.as_ref() {
                if let Some(v) = r.voice.as_ref() {
                    v.stop_soundpad();
                    show_toast(ui, &mut state.toast_expires, "Som parado.");
                }
            }
        }
        AppCommand::AddCustomSound => {
            if state.config.soundpad_sounds.len() >= SOUND_MAX_COUNT {
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    "Limite de 30 sons no soundpad atingido.",
                );
            } else if let Some(path) = pick_wav_file_dialog() {
                match import_wav_file(&path) {
                    Ok(saved) => {
                        let name = saved.name.clone();
                        state.config.soundpad_sounds.push(saved);
                        let _ = state.config.save(&default_config_path());
                        push_custom_sounds_ui(ui, &state.config, hotkeys);
                        show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Som \"{name}\" adicionado ao soundpad!"),
                        );
                    }
                    Err(err) => {
                        show_toast(ui, &mut state.toast_expires, &err);
                    }
                }
            }
        }
        AppCommand::DeleteCustomSound(id) => {
            if let Some(pos) = state.config.soundpad_sounds.iter().position(|s| s.id == id) {
                let removed = state.config.soundpad_sounds.remove(pos);
                remove_saved_sound_file(&removed);
                let _ = state.config.save(&default_config_path());
                push_custom_sounds_ui(ui, &state.config, hotkeys);
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Som \"{}\" removido.", removed.name),
                );
            }
        }
        AppCommand::SetScreenVolume(pct) => {
            let gain = (pct.clamp(0, 200) as f32) / 100.0;
            if let Some(r) = state.room.as_ref() {
                if let Some(v) = r.voice.as_ref() {
                    v.set_screen_volume(gain);
                }
            }
        }
        AppCommand::ToggleInvisible => {
            state.config.invisible = !state.config.invisible;
            let _ = state.config.save(&default_config_path());
            let inv = state.config.invisible;
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_invisible(inv);
                }
            });
            show_toast(
                ui,
                &mut state.toast_expires,
                if inv {
                    "Modo invisível ativado — amigos não verão em que sala você está."
                } else {
                    "Status alterado para Online."
                },
            );
        }
        AppCommand::SendGroupGif(url) => {
            let clean = url.trim();
            if let Some(gid) = state.active_group_id {
                if clean.starts_with("https://") {
                    let api = api_client(&state.config);
                    match api.post_group_gif(gid, state.active_channel_id, clean) {
                        Ok(_) => refresh_active_group_ui(ui, state),
                        Err(e) => show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Não deu para enviar o GIF: {e}"),
                        ),
                    }
                }
            }
        }
        AppCommand::PasteGroupImage => {
            if let Some(gid) = state.active_group_id {
                let Some(raw) = read_clipboard_image_png() else {
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        "Nenhuma imagem na área de transferência. Tire um print ou copie uma imagem primeiro.",
                    );
                    return true;
                };
                let Some((bytes, mime)) = prepare_image_for_upload(&raw) else {
                    show_toast(
                        ui,
                        &mut state.toast_expires,
                        "Não deu para preparar a imagem para envio (limite 512 KB).",
                    );
                    return true;
                };
                let api = api_client(&state.config);
                match api.upload_group_image(gid, state.active_channel_id, &bytes, mime) {
                    Ok(_) => {
                        refresh_active_group_ui(ui, state);
                        show_toast(ui, &mut state.toast_expires, "Print enviado!");
                    }
                    Err(e) => show_toast(
                        ui,
                        &mut state.toast_expires,
                        &format!("Erro ao enviar imagem: {e}"),
                    ),
                }
            }
        }
        AppCommand::UploadGroupImageFile => {
            if let Some(gid) = state.active_group_id {
                if let Some(path) = pick_image_file_dialog("Enviar imagem no chat do grupo") {
                    match std::fs::read(&path) {
                        Ok(raw) => {
                            if let Some((payload, mime)) = prepare_image_for_upload(&raw) {
                                let api = api_client(&state.config);
                                match api.upload_group_image(
                                    gid,
                                    state.active_channel_id,
                                    &payload,
                                    mime,
                                ) {
                                    Ok(_) => {
                                        refresh_active_group_ui(ui, state);
                                        show_toast(ui, &mut state.toast_expires, "Imagem enviada!");
                                    }
                                    Err(e) => show_toast(
                                        ui,
                                        &mut state.toast_expires,
                                        &format!("Erro ao enviar imagem: {e}"),
                                    ),
                                }
                            } else {
                                show_toast(
                                    ui,
                                    &mut state.toast_expires,
                                    "Formato de imagem não suportado ou arquivo grande demais.",
                                );
                            }
                        }
                        Err(e) => show_toast(
                            ui,
                            &mut state.toast_expires,
                            &format!("Erro ao ler arquivo: {e}"),
                        ),
                    }
                }
            }
        }
        AppCommand::SearchGifs(query) => {
            let ui_loading = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_loading.upgrade() {
                    w.set_gif_loading(true);
                }
            });
            let api = api_client(&state.config);
            let ui_res = ui.clone();
            let _ = std::thread::Builder::new()
                .name("cpx-gif-search".to_owned())
                .spawn(move || {
                    let results = api.search_gifs(&query).unwrap_or_default();
                    let mut raw_gifs: Vec<RawGifItem> = Vec::new();
                    for g in results.into_iter().take(16) {
                        let preview_url = if !g.preview.url.is_empty() {
                            g.preview.url.as_str()
                        } else {
                            g.gif.url.as_str()
                        };
                        let preview = if !preview_url.is_empty() {
                            api.fetch_url_bytes(preview_url)
                                .ok()
                                .and_then(|b| decode_image_bytes(&b, 160))
                        } else {
                            None
                        };
                        if !g.gif.url.is_empty() {
                            raw_gifs.push(RawGifItem {
                                title: g.title,
                                gif_url: g.gif.url,
                                preview,
                            });
                        }
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_res.upgrade() {
                            let items: Vec<GifPickerItem> =
                                raw_gifs.into_iter().map(RawGifItem::into_slint).collect();
                            w.set_gif_results(ModelRc::new(VecModel::from(items)));
                            w.set_gif_loading(false);
                        }
                    });
                });
        }
        AppCommand::CopyText { text, label } => {
            if copy_to_clipboard(&text) {
                show_toast(ui, &mut state.toast_expires, &label);
            } else {
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Copie manualmente: {text}"),
                );
            }
        }
        AppCommand::RefreshAudioDevices => {
            refresh_audio_devices_ui(ui, &state.config);
            show_toast(
                ui,
                &mut state.toast_expires,
                "Lista de microfones e saídas atualizada.",
            );
        }
        AppCommand::SelectInputDevice(id) => {
            state.config.voice.input_device = id.clone();
            let _ = state.config.save(&default_config_path());
            if let Some(r) = state.room.as_mut() {
                if r.voice_joined {
                    restart_voice_preserving_state(r, &state.config);
                }
            }
            let label = if id.is_empty() {
                "Microfone: Padrão do sistema".to_owned()
            } else {
                let name = list_input_devices()
                    .into_iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name)
                    .unwrap_or_else(|| "dispositivo selecionado".to_owned());
                format!("Microfone: {name}")
            };
            show_toast(ui, &mut state.toast_expires, &label);
        }
        AppCommand::SelectOutputDevice(id) => {
            state.config.voice.output_device = id.clone();
            let _ = state.config.save(&default_config_path());
            if let Some(r) = state.room.as_mut() {
                if r.voice_joined {
                    restart_voice_preserving_state(r, &state.config);
                }
            }
            let label = if id.is_empty() {
                "Saída de áudio: Padrão do sistema".to_owned()
            } else {
                let name = list_output_devices()
                    .into_iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name)
                    .unwrap_or_else(|| "dispositivo selecionado".to_owned());
                format!("Saída de áudio: {name}")
            };
            show_toast(ui, &mut state.toast_expires, &label);
        }
        AppCommand::SetAutostart(enabled) => match crate::desktop_shell::set_autostart(enabled) {
            Ok(()) => {
                state.config.autostart = enabled;
                let _ = state.config.save(&default_config_path());
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    if enabled {
                        "CPX Call será aberto automaticamente ao iniciar o sistema."
                    } else {
                        "Inicialização automática desativada."
                    },
                );
            }
            Err(err) => {
                let ui_c = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_autostart_enabled(!enabled);
                    }
                });
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("Não deu para alterar inicialização automática: {err}"),
                );
            }
        },
        AppCommand::SetMinimizeToTray(enabled) => {
            state.config.minimize_to_tray = enabled;
            let _ = state.config.save(&default_config_path());
            show_toast(
                ui,
                &mut state.toast_expires,
                if enabled {
                    "Fechar a janela mantém o app na bandeja perto do relógio."
                } else {
                    "Fechar a janela encerrará o app completamente."
                },
            );
        }
        AppCommand::SetNotificationsEnabled(enabled) => {
            state.config.notifications_enabled = enabled;
            let _ = state.config.save(&default_config_path());
            show_toast(
                ui,
                &mut state.toast_expires,
                if enabled {
                    "Avisos do sistema ativados."
                } else {
                    "Avisos do sistema desativados."
                },
            );
        }
        AppCommand::SetOverlayEnabled(enabled) => {
            state.config.overlay_enabled = enabled;
            let _ = state.config.save(&default_config_path());
            sync_overlay(&state.overlay, &state.config, state.room.as_ref());
            show_toast(
                ui,
                &mut state.toast_expires,
                if enabled {
                    "Overlay no jogo ativado."
                } else {
                    "Overlay no jogo desativado."
                },
            );
        }
        AppCommand::SetOverlayCorner(corner) => {
            let norm = OverlayCorner::parse(&corner).as_str().to_owned();
            state.config.overlay_corner = norm;
            let _ = state.config.save(&default_config_path());
            sync_overlay(&state.overlay, &state.config, state.room.as_ref());
        }
        AppCommand::BeginHotkeyCapture(target_name) => {
            let target = match target_name.as_str() {
                "ptt" => Some(CaptureTarget::PttKey),
                "mute" => Some(CaptureTarget::MuteShortcut),
                "deafen" => Some(CaptureTarget::DeafenShortcut),
                _ => None,
            };
            if let Some(t) = target {
                hotkeys.begin_capture(t);
                let ui_c = ui.clone();
                let label = SharedString::from(target_name);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_capturing_hotkey(label);
                    }
                });
            }
        }
        AppCommand::CancelHotkeyCapture | AppCommand::HotkeyCaptureCancelled => {
            hotkeys.cancel_capture();
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_capturing_hotkey(SharedString::new());
                }
            });
        }
        AppCommand::HotkeyCaptured { target, spec } => {
            hotkeys.cancel_capture();
            match target {
                CaptureTarget::PttKey => {
                    state.config.voice.ptt_key = spec.clone();
                }
                CaptureTarget::MuteShortcut => {
                    state.config.voice.mute_shortcut = spec.clone();
                }
                CaptureTarget::DeafenShortcut => {
                    state.config.voice.deafen_shortcut = spec.clone();
                }
                CaptureTarget::SoundShortcut(_) => {}
            }
            let _ = state.config.save(&default_config_path());
            hotkeys.update(HotkeyConfig::from_strings(
                &state.config.voice.ptt_key,
                &state.config.voice.mute_shortcut,
                &state.config.voice.deafen_shortcut,
            ));
            let ui_c = ui.clone();
            let spec_s = SharedString::from(&spec);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_capturing_hotkey(SharedString::new());
                    match target {
                        CaptureTarget::PttKey => w.set_ptt_key(spec_s),
                        CaptureTarget::MuteShortcut => w.set_mute_shortcut(spec_s),
                        CaptureTarget::DeafenShortcut => w.set_deafen_shortcut(spec_s),
                        CaptureTarget::SoundShortcut(_) => {}
                    }
                }
            });
            show_toast(
                ui,
                &mut state.toast_expires,
                &format!("Atalho salvo: {spec}"),
            );
        }
        AppCommand::ResetDefaultShortcuts => {
            hotkeys.cancel_capture();
            state.config.voice.ptt_key = "KeyV".to_owned();
            state.config.voice.mute_shortcut = "Ctrl+Shift+KeyM".to_owned();
            state.config.voice.deafen_shortcut = "Ctrl+Shift+KeyD".to_owned();
            let _ = state.config.save(&default_config_path());
            hotkeys.update(HotkeyConfig::from_strings(
                &state.config.voice.ptt_key,
                &state.config.voice.mute_shortcut,
                &state.config.voice.deafen_shortcut,
            ));
            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_capturing_hotkey(SharedString::new());
                    w.set_ptt_key(SharedString::from("KeyV"));
                    w.set_mute_shortcut(SharedString::from("Ctrl+Shift+KeyM"));
                    w.set_deafen_shortcut(SharedString::from("Ctrl+Shift+KeyD"));
                }
            });
            show_toast(
                ui,
                &mut state.toast_expires,
                "Atalhos restaurados para o padrão.",
            );
        }
        AppCommand::PlaySoundpadIndex(idx) => {
            if let Some(custom) = state.config.soundpad_sounds.get(idx).cloned() {
                play_soundpad_by_id(ui, state, &custom.id);
            } else {
                const BUILTINS: [&str; 6] =
                    ["buzina", "vitoria", "derrota", "moeda", "alarme", "ping"];
                if let Some(&id) = BUILTINS.get(idx) {
                    play_soundpad_by_id(ui, state, id);
                }
            }
        }
        AppCommand::UpdateAvailable { version, url } => {
            let ui_c = ui.clone();
            let v_s = SharedString::from(version);
            let u_s = SharedString::from(url);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_update_available_version(v_s);
                    w.set_update_release_url(u_s);
                }
            });
        }
        AppCommand::ImageCached { key, image } => {
            state.image_inflight.remove(&key);
            if state.image_cache.len() > 80 {
                state.image_cache.clear();
            }
            state.image_cache.insert(key, image);
            if state.active_group_id.is_some() {
                refresh_active_group_ui(ui, state);
            }
            if state.active_dm_friend.is_some() {
                refresh_dm_ui(ui, state);
            }
            if let Some(r) = state.room.as_ref() {
                push_room_ui_with_cache(
                    ui,
                    &state.config,
                    &state.overlay,
                    r,
                    &mut state.image_cache,
                    &mut state.image_inflight,
                    &state.cmd_tx,
                );
            }
        }
    }
    true
}

fn resolve_room_title(state: &EngineState, room_id: &str) -> String {
    for g in &state.groups {
        if let Some(s) = g.salas.iter().find(|s| s.id == room_id) {
            if !s.nome.trim().is_empty() {
                if !g.nome.trim().is_empty() {
                    return format!("{} · {}", g.nome.trim(), s.nome.trim());
                }
                return s.nome.trim().to_owned();
            }
        }
    }
    if let Some(saved) = state.config.saved_rooms.iter().find(|r| r.id == room_id) {
        if !saved.name.trim().is_empty() {
            return saved.name.trim().to_owned();
        }
    }
    room_id.to_owned()
}

fn refresh_audio_devices_ui(ui: &Weak<MainWindow>, config: &AppConfig) {
    let mut inputs = vec![AudioDeviceItem {
        id: SharedString::new(),
        name: SharedString::from("Padrão do sistema"),
    }];
    for d in list_input_devices() {
        inputs.push(AudioDeviceItem {
            id: SharedString::from(d.id),
            name: SharedString::from(d.name),
        });
    }
    let mut outputs = vec![AudioDeviceItem {
        id: SharedString::new(),
        name: SharedString::from("Padrão do sistema"),
    }];
    for d in list_output_devices() {
        outputs.push(AudioDeviceItem {
            id: SharedString::from(d.id),
            name: SharedString::from(d.name),
        });
    }
    let sel_in = SharedString::from(&config.voice.input_device);
    let sel_out = SharedString::from(&config.voice.output_device);
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_input_devices(ModelRc::new(VecModel::from(inputs)));
            w.set_output_devices(ModelRc::new(VecModel::from(outputs)));
            w.set_selected_input_device(sel_in);
            w.set_selected_output_device(sel_out);
        }
    });
}

fn restart_voice_preserving_state(room: &mut ActiveRoom, config: &AppConfig) {
    let was_muted = room.voice_muted;
    let was_deafened = room.voice_deafened;
    room.voice = None;
    room.voice_rx = None;
    start_voice(room, config);
    if let Some(v) = room.voice.as_ref() {
        room.voice_muted = was_muted;
        room.voice_deafened = was_deafened;
        v.set_muted(was_muted);
        v.set_deafened(was_deafened);
        room.client.set_voice(VoiceState {
            joined: true,
            muted: was_muted || was_deafened,
        });
    }
}

fn open_room(
    config: &AppConfig,
    room_id: &str,
    room_title: String,
    owner_key: String,
) -> Result<ActiveRoom, String> {
    let (ev_tx, room_rx) = mpsc::channel();
    let params = RoomJoinParams {
        server_url: config.server_url.clone(),
        room_id: room_id.to_owned(),
        owner_key,
        device_key: config.device_key.clone(),
        session_token: (!config.session_token.is_empty()).then(|| config.session_token.clone()),
        profile: profile_from(config),
        friend_secret: (!config.invisible).then(|| config.friend_secret.clone()),
    };
    let client = RoomClient::connect(params, move |ev| {
        let _ = ev_tx.send(ev);
    })?;
    Ok(ActiveRoom {
        room_id: room_id.to_owned(),
        room_title,
        client,
        room_rx,
        mesh: MeshRtc::new(MeshConfig::default()),
        native_recv: NativeReceiver::new(None),
        my_id: None,
        owner: None,
        locked: false,
        max_peers: 12,
        ice: Vec::new(),
        peers: BTreeMap::new(),
        peer_volumes_pct: BTreeMap::new(),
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
        ptt_active: false,
        local_speaking: false,
        voice: None,
        voice_rx: None,
        watching_peer: None,
        decoder: None,
        received_video_frame: false,
        last_pli_at: None,
        frame_counter: 0,
        fps_window_start: Instant::now(),
        last_video_stats: String::new(),
        local_share: None,
        share_rx: None,
        local_cam: None,
        local_cam_frame: None,
        cam_watchers: HashSet::new(),
        cam_decoders: HashMap::new(),
        cam_frames: HashMap::new(),
        last_cam_ui_push: Instant::now(),
    })
}

fn start_voice(room: &mut ActiveRoom, config: &AppConfig) {
    let (vtx, vrx) = mpsc::channel();
    match VoiceEngine::start_with_devices(
        parse_noise(&config.voice.noise_suppression),
        config.voice.volume,
        Some(&config.voice.input_device),
        Some(&config.voice.output_device),
        move |ev| {
            let _ = vtx.send(ev);
        },
    ) {
        Ok(engine) => {
            engine.set_ptt_enabled(config.voice.ptt);
            engine.set_ptt_pressed(room.ptt_active);
            for (&pid, &pct) in &room.peer_volumes_pct {
                engine.set_peer_gain(pid, (pct as f32) / 100.0);
            }
            engine.play_local_cue(synth_tone(580.0, 65, 0.14), 1.0);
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

fn compute_share_bitrate(width: u32, height: u32, fps: u32) -> u32 {
    let max_bps: u64 = if height >= 1440 {
        12_000_000
    } else if height >= 1080 {
        8_500_000
    } else {
        6_000_000
    };
    ((width as u64 * height as u64 * fps as u64 * 9) / 100).clamp(800_000, max_bps) as u32
}

fn start_local_share(
    room: &mut ActiveRoom,
    config: &AppConfig,
    source: Option<&CaptureSource>,
    want_audio: bool,
) -> Result<(), String> {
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
    let max_h = config.quality.height.clamp(480, 1440);
    let fps = config.quality.fps.clamp(15, 60);

    let target_pid = source.and_then(window_pid_for_source);
    let system_audio = if want_audio {
        match open_system_audio_monitor_for_pid(target_pid) {
            Ok(mon) => match OpusStereoEncoder::new() {
                Ok(enc) => Some((mon, enc)),
                Err(e) => {
                    room.chat.push(ChatEntry {
                        author_id: None,
                        author_name: String::new(),
                        text: format!("Som da tela indisponível ({e}); transmitindo só vídeo."),
                        system: true,
                    });
                    None
                }
            },
            Err(e) => {
                room.chat.push(ChatEntry {
                    author_id: None,
                    author_name: String::new(),
                    text: format!("Som da tela indisponível ({e}); transmitindo só vídeo."),
                    system: true,
                });
                None
            }
        }
    } else {
        None
    };
    let audio_active = system_audio.is_some();
    let label = source.map(|s| s.label.as_str()).unwrap_or("Tela principal");
    let audio_tag = if audio_active { " · com som" } else { "" };

    // On Windows, prefer zero-copy GPU capture + H.264 hardware encoding
    // (WGC → D3D11 VideoProcessor → Media Foundation NVENC/AMF/QuickSync).
    // Falls back automatically to GDI + OpenH264 on headless VMs or unsupported GPUs.
    #[cfg(windows)]
    {
        let est_w = (((max_h * 16) / 18) * 2).max(2);
        let init_br = compute_share_bitrate(est_w, max_h, fps);
        let gpu_session = ShareSession::start(
            ShareConfig {
                initial_bitrate: init_br,
                min_bitrate: 400_000,
                max_bitrate: init_br,
                enable_audio: audio_active,
                stun_servers: stun_servers.clone(),
                turn_servers: turn_servers.clone(),
                host_ip: None,
            },
            {
                let stx_gpu = stx.clone();
                move |ev| {
                    let _ = stx_gpu.send(ev);
                }
            },
        )?;
        let gpu_pusher = gpu_session.frame_pusher();
        let gpu_target = crate::win_gpu_share::CaptureTarget::parse(source.map(|s| s.id.as_str()));
        let gpu_cfg = crate::win_gpu_share::Config {
            width: 0,
            height: max_h,
            fps,
            bitrate: init_br,
            target: gpu_target,
        };
        if let Ok(gpu_sharer) = crate::win_gpu_share::Sharer::start(gpu_cfg, move |au| {
            gpu_pusher.push(au.into_frame(Instant::now()));
        }) {
            let (gw, gh) = gpu_sharer.dimensions();
            let actual_br = compute_share_bitrate(gw, gh, fps);
            if actual_br != init_br {
                gpu_session.set_bitrate_bounds(400_000, actual_br);
                gpu_sharer.set_bitrate(actual_br);
            }
            room.chat.push(ChatEntry {
                author_id: None,
                author_name: String::new(),
                text: format!(
                    "Compartilhando {label} (GPU {} · {}×{} · {} fps{audio_tag}).",
                    gpu_sharer.encoder_name(),
                    gw,
                    gh,
                    fps
                ),
                system: true,
            });
            let stop = Arc::new(AtomicBool::new(false));
            let keyframe = Arc::new(AtomicBool::new(false));
            let target_bitrate = Arc::new(AtomicU32::new(actual_br));
            let audio_muted = Arc::new(AtomicBool::new(false));
            let audio_thread = if let Some((mut monitor, mut opus)) = system_audio {
                let audio_pusher = gpu_session.audio_pusher();
                let stop_a = stop.clone();
                let muted_a = audio_muted.clone();
                std::thread::Builder::new()
                    .name("cpx-native-share-audio".to_owned())
                    .spawn(move || {
                        run_share_audio_loop(
                            &mut *monitor,
                            &mut opus,
                            audio_pusher,
                            stop_a,
                            muted_a,
                        );
                    })
                    .ok()
            } else {
                None
            };
            for (&id, peer) in &room.peers {
                if peer.watches_me {
                    gpu_session.add_viewer(id);
                }
            }
            room.local_share = Some(LocalShareRunner {
                stop,
                keyframe,
                target_bitrate,
                has_audio: audio_active,
                audio_muted,
                source: source.cloned(),
                gpu_sharer: Some(gpu_sharer),
                video_thread: None,
                audio_thread,
                session: gpu_session,
            });
            room.share_rx = Some(srx);
            room.client.set_sharing(ShareInfo {
                sharing: true,
                audio: audio_active,
                mode: Some("jogo".to_owned()),
                height: Some(gh),
                fps: Some(fps),
            });
            return Ok(());
        }
    }

    let mut capturer = match source {
        Some(src) => match ScreenCapture::open_source(src, max_h) {
            Ok(cap) => Some(cap),
            Err(reason) => {
                if matches!(src.kind, crate::capture::CaptureSourceKind::WaylandPortal) {
                    return Err(reason);
                }
                room.chat.push(ChatEntry {
                    author_id: None,
                    author_name: String::new(),
                    text: format!(
                        "Captura de tela indisponível ({reason}); usando quadro de teste."
                    ),
                    system: true,
                });
                None
            }
        },
        None => match ScreenCapture::open() {
            Ok(cap) => Some(cap),
            Err(reason) => {
                room.chat.push(ChatEntry {
                    author_id: None,
                    author_name: String::new(),
                    text: format!(
                        "Captura de tela indisponível ({reason}); usando quadro de teste."
                    ),
                    system: true,
                });
                None
            }
        },
    };
    let (width, height) = if let Some(cap) = capturer.as_ref() {
        let (sw, sh) = cap.source_dimensions();
        fit_dimensions(sw, sh, max_h)
    } else {
        (((max_h * 16) / 18) * 2, max_h)
    };
    let bitrate = compute_share_bitrate(width, height, fps);

    if let Some(cap) = capturer.as_ref() {
        room.chat.push(ChatEntry {
            author_id: None,
            author_name: String::new(),
            text: format!(
                "Compartilhando {label} ({} · {}×{} · {} fps{audio_tag}).",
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
            enable_audio: audio_active,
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
    let target_bitrate = Arc::new(AtomicU32::new(bitrate));
    let stop_c = stop.clone();
    let kf_c = keyframe.clone();
    let br_c = target_bitrate.clone();
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let video_thread = std::thread::Builder::new()
        .name("cpx-native-share-src".to_owned())
        .spawn(move || {
            let mut active_bitrate = bitrate;
            let mut enc = match PortableH264Encoder::new(
                width as usize,
                height as usize,
                active_bitrate,
                fps as f32,
            ) {
                Ok(e) => {
                    let _ = init_tx.send(Ok(()));
                    e
                }
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };
            let interval = Duration::from_micros(1_000_000 / fps.max(1) as u64);
            let rtp_step = 90_000 / fps.max(1) as u64;
            let mut tick = 0u64;
            let mut rtp_time = 0u64;
            let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
            let mut had_real_frame = false;
            let mut last_reconfig = Instant::now();
            while !stop_c.load(Ordering::Relaxed) {
                let start = Instant::now();
                let desired_br = br_c.load(Ordering::Relaxed);
                if desired_br > 0
                    && last_reconfig.elapsed() >= Duration::from_secs(2)
                    && desired_br.abs_diff(active_bitrate) * 4 >= active_bitrate
                {
                    if let Ok(new_enc) = PortableH264Encoder::new(
                        width as usize,
                        height as usize,
                        desired_br,
                        fps as f32,
                    ) {
                        enc = new_enc;
                        active_bitrate = desired_br;
                        last_reconfig = start;
                        kf_c.store(true, Ordering::Relaxed);
                    }
                }
                if kf_c.swap(false, Ordering::Relaxed) {
                    enc.force_intra();
                }
                let captured = match capturer.as_mut() {
                    Some(cap) => cap.capture_rgb(width, height, &mut rgb).is_ok(),
                    None => false,
                };
                if captured {
                    had_real_frame = true;
                } else if !had_real_frame {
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

    match init_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            stop.store(true, Ordering::Relaxed);
            let _ = video_thread.join();
            return Err(format!("codificador H.264 falhou: {e}"));
        }
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            let _ = video_thread.join();
            return Err("codificador H.264 não respondeu".to_owned());
        }
    }

    let audio_muted = Arc::new(AtomicBool::new(false));
    let audio_thread = if let Some((mut monitor, mut opus)) = system_audio {
        let audio_pusher = session.audio_pusher();
        let stop_a = stop.clone();
        let muted_a = audio_muted.clone();
        std::thread::Builder::new()
            .name("cpx-native-share-audio".to_owned())
            .spawn(move || {
                run_share_audio_loop(&mut *monitor, &mut opus, audio_pusher, stop_a, muted_a);
            })
            .ok()
    } else {
        None
    };

    for (&id, peer) in &room.peers {
        if peer.watches_me {
            session.add_viewer(id);
        }
    }

    room.local_share = Some(LocalShareRunner {
        stop,
        keyframe,
        target_bitrate,
        has_audio: audio_active,
        audio_muted,
        source: source.cloned(),
        #[cfg(windows)]
        gpu_sharer: None,
        video_thread: Some(video_thread),
        audio_thread,
        session,
    });
    room.share_rx = Some(srx);
    room.client.set_sharing(ShareInfo {
        sharing: true,
        audio: audio_active,
        mode: Some("jogo".to_owned()),
        height: Some(height),
        fps: Some(fps),
    });
    Ok(())
}

fn run_share_audio_loop(
    monitor: &mut dyn cpx_voice::StereoAudioInput,
    opus: &mut OpusStereoEncoder,
    pusher: AudioPusher,
    stop: Arc<AtomicBool>,
    audio_muted: Arc<AtomicBool>,
) {
    let mut stereo = [0.0f32; FRAME_SAMPLES * 2];
    let mut rtp_ts = 0u64;
    while !stop.load(Ordering::Relaxed) {
        if !monitor.read_stereo_frame(&mut stereo) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        if audio_muted.load(Ordering::Relaxed) {
            stereo.fill(0.0);
        }
        if let Ok(pkt) = opus.encode(&stereo) {
            pusher.push(AudioPacket {
                data: Arc::from(pkt),
                captured: Instant::now(),
                rtp_time_48khz: rtp_ts,
            });
        }
        rtp_ts = rtp_ts.wrapping_add(FRAME_RTP_TICKS);
    }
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

struct PumpRoomOutcome {
    dirty: bool,
    turned_away: Option<String>,
}

fn close_room_ui(ui: &Weak<MainWindow>, status_text: &str) {
    let ui_c = ui.clone();
    let status = SharedString::from(status_text);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_in_room(false);
            w.set_viewing_room(false);
            w.set_watching_video(false);
            w.set_sharing_screen(false);
            w.set_voice_joined(false);
            w.set_camera_on(false);
            w.set_ptt_active(false);
            w.set_share_picker_open(false);
            w.set_status_text(status);
        }
    });
}

fn pump_room_events(
    room: &mut ActiveRoom,
    config: &AppConfig,
    ui: &Weak<MainWindow>,
    toast_expires: &mut Option<Instant>,
) -> PumpRoomOutcome {
    let mut dirty = false;
    let mut turned_away = None;
    while let Ok(ev) = room.room_rx.try_recv() {
        dirty = true;
        match ev {
            RoomEvent::Connected {
                my_id,
                owner,
                locked,
                max_peers,
                ice,
                peers,
                reconnected,
            } => {
                room.my_id = Some(my_id);
                room.owner = owner;
                room.locked = locked;
                room.max_peers = max_peers;
                room.peers.clear();
                room.peer_volumes_pct.clear();
                room.watching_peer = None;
                room.decoder = None;
                room.received_video_frame = false;
                room.last_pli_at = None;
                room.frame_counter = 0;
                room.last_video_stats.clear();
                if let Some(v) = room.voice.as_ref() {
                    v.clear_screen_audio();
                }
                let mut stun: Vec<String> = ice.iter().flat_map(IceServer::stun_urls).collect();
                if stun.is_empty() {
                    stun.push("stun:stun.cloudflare.com:3478".to_owned());
                    stun.push("stun:stun.l.google.com:19302".to_owned());
                }
                let turn: Vec<TurnServer> = ice
                    .iter()
                    .flat_map(IceServer::turn_udp_entries)
                    .map(|(url, username, credential)| TurnServer {
                        url,
                        username,
                        credential,
                    })
                    .collect();
                room.native_recv.clear();
                room.native_recv.set_ice_servers(&stun, &turn);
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
                if !reconnected && !room.voice_joined {
                    start_voice(room, config);
                }
                room.chat.push(ChatEntry {
                    author_id: None,
                    author_name: String::new(),
                    text: if reconnected {
                        "Reconectado à chamada.".to_owned()
                    } else if room.voice_joined {
                        "Você entrou na chamada de voz.".to_owned()
                    } else {
                        "Você entrou na sala. Clique em Entrar na voz para falar.".to_owned()
                    },
                    system: true,
                });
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
                let msg = reason.message_pt();
                room.status = msg.clone();
                show_toast(ui, toast_expires, &msg);
                turned_away = Some(msg);
                break;
            }
            RoomEvent::PeerJoined(id) => {
                room.peers.insert(id, PeerState::new(id));
                let _ = room.mesh.add_peer(id, false, Instant::now());
            }
            RoomEvent::PeerLeft(id) => {
                room.peers.remove(&id);
                room.peer_volumes_pct.remove(&id);
                room.cam_watchers.remove(&id);
                room.cam_decoders.remove(&id);
                room.cam_frames.remove(&id);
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
                    room.received_video_frame = false;
                    room.last_pli_at = None;
                    room.last_video_stats.clear();
                    if let Some(v) = room.voice.as_ref() {
                        v.clear_screen_audio();
                    }
                }
            }
            RoomEvent::PeerUpdated(peer) => {
                let id = peer.id;
                let was_watching_me = room.peers.get(&id).is_some_and(|p| p.watches_me);
                let was_sharing = room.peers.get(&id).is_some_and(|p| p.sharing);
                let was_cam = room.peers.get(&id).is_some_and(|p| p.cam_on);
                let now_watching_me = peer.watches_me;
                let now_sharing = peer.sharing;
                let now_cam = peer.cam_on;
                let peer_name = peer.display_name();
                if now_cam && !was_cam {
                    room.client.send_signal(id, json!({ "camWatch": true }));
                    room.mesh.request_camera_keyframe(id);
                } else if !now_cam && was_cam {
                    room.cam_decoders.remove(&id);
                    room.cam_frames.remove(&id);
                }
                if room.watching_peer == Some(id) && !peer.sharing {
                    room.watching_peer = None;
                    room.native_recv.close(id);
                    room.decoder = None;
                    room.received_video_frame = false;
                    room.last_pli_at = None;
                    room.last_video_stats.clear();
                    if let Some(v) = room.voice.as_ref() {
                        v.clear_screen_audio();
                    }
                }
                room.peers.insert(id, peer);
                if now_sharing && !was_sharing && config.notifications_enabled {
                    send_notification(
                        "CPX Call",
                        &format!("{peer_name} começou a compartilhar a tela."),
                    );
                }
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
                if let Some(want_cam) = data.get("camWatch").and_then(Value::as_bool) {
                    if want_cam {
                        room.cam_watchers.insert(from);
                        if let Some(cam) = room.local_cam.as_ref() {
                            cam.keyframe.store(true, Ordering::Relaxed);
                        }
                    } else {
                        room.cam_watchers.remove(&from);
                    }
                }
                if let Some(sound_name) = data.get("sound").and_then(Value::as_str) {
                    let clean: String = sound_name
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(24)
                        .collect();
                    let who = room
                        .peers
                        .get(&from)
                        .map(PeerState::display_name)
                        .unwrap_or_else(|| format!("Participante {from}"));
                    let msg = if clean.is_empty() {
                        format!("🔊 {who} tocou um som")
                    } else {
                        format!("🔊 {who}: {clean}")
                    };
                    show_toast(ui, toast_expires, &msg);
                }
                handle_webrtc_signal(room, from, &data);
            }
            RoomEvent::Chat(entry) => {
                if !entry.system && entry.author_id != room.my_id {
                    if config.notifications_enabled {
                        send_notification(
                            &format!("CPX Call · {}", entry.author_name),
                            &entry.text,
                        );
                    }
                    let ui_c = ui.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ui_c.upgrade() {
                            if !w.get_room_chat_open() {
                                w.set_unread_chat_count(w.get_unread_chat_count() + 1);
                            }
                        }
                    });
                }
                room.chat.push(entry);
                if room.chat.len() > 200 {
                    room.chat.remove(0);
                }
            }
            RoomEvent::Wake { from_name, .. } => {
                let msg = format!("🔔 {from_name} chamou sua atenção!");
                show_toast(ui, toast_expires, &msg);
                if let Some(v) = room.voice.as_ref() {
                    v.play_local_cue(synth_tone(880.0, 120, 0.22), 1.0);
                }
                if config.notifications_enabled {
                    send_notification(
                        "CPX Call · Acorda!",
                        &format!("{from_name} chamou você na sala."),
                    );
                }
            }
            RoomEvent::Reaction { from, emoji } => {
                let who = room
                    .peers
                    .get(&from)
                    .map(PeerState::display_name)
                    .unwrap_or_else(|| format!("Participante {from}"));
                show_toast(ui, toast_expires, &format!("{who} reagiu: {emoji}"));
            }
            RoomEvent::RoomMeta { owner, locked } => {
                room.owner = owner;
                room.locked = locked;
            }
        }
    }
    PumpRoomOutcome { dirty, turned_away }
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

fn start_local_camera() -> Result<LocalCameraRunner, String> {
    let mut cam = CameraCapture::open()?;
    let mut enc = PortableH264Encoder::new(
        CAM_WIDTH as usize,
        CAM_HEIGHT as usize,
        CAM_BITRATE,
        CAM_FPS as f32,
    )?;
    let stop = Arc::new(AtomicBool::new(false));
    let keyframe = Arc::new(AtomicBool::new(true));
    let (tx, rx) = mpsc::sync_channel::<(Frame, RgbFrame)>(2);
    let stop_c = stop.clone();
    let kf_c = keyframe.clone();
    let thread = std::thread::Builder::new()
        .name("cpx-cam-cap".to_owned())
        .spawn(move || {
            let interval = Duration::from_secs_f64(1.0 / f64::from(CAM_FPS));
            let rtp_step = (90_000 / CAM_FPS) as u64;
            let mut rtp_time = 0u64;
            let mut rgb = vec![0u8; (CAM_WIDTH * CAM_HEIGHT * 3) as usize];
            while !stop_c.load(Ordering::Relaxed) {
                let start = Instant::now();
                match cam.read_rgb_frame(&mut rgb) {
                    Ok(true) => {
                        if kf_c.swap(false, Ordering::Relaxed) {
                            enc.force_intra();
                        }
                        if let Ok((data, is_kf)) = enc.encode_rgb(&rgb) {
                            let frame = Frame {
                                data: Arc::from(data),
                                keyframe: is_kf,
                                captured: start,
                                rtp_time_90khz: rtp_time,
                            };
                            let preview = RgbFrame {
                                width: CAM_WIDTH,
                                height: CAM_HEIGHT,
                                rgb: rgb.clone(),
                            };
                            let _ = tx.try_send((frame, preview));
                        }
                        rtp_time = rtp_time.wrapping_add(rtp_step);
                    }
                    Ok(false) => {}
                    Err(_) => break,
                }
                let elapsed = start.elapsed();
                if elapsed < interval {
                    std::thread::sleep(interval - elapsed);
                }
            }
        })
        .map_err(|e| format!("thread de câmera: {e}"))?;

    Ok(LocalCameraRunner {
        stop,
        keyframe,
        rx,
        thread: Some(thread),
    })
}

fn pump_camera_events(room: &mut ActiveRoom) -> bool {
    let mut dirty = false;
    let mut frames = Vec::new();
    if let Some(cam) = room.local_cam.as_ref() {
        while let Ok(item) = cam.rx.try_recv() {
            frames.push(item);
        }
    }
    if frames.is_empty() {
        return false;
    }
    let watchers: Vec<u64> = if room.cam_watchers.is_empty() {
        room.peers.keys().copied().collect()
    } else {
        room.cam_watchers.iter().copied().collect()
    };
    for (h264, preview) in frames {
        if !watchers.is_empty() {
            room.mesh.send_camera_video(&h264, &watchers);
        }
        room.local_cam_frame = Some(Arc::new(preview));
        if room.last_cam_ui_push.elapsed() >= Duration::from_millis(80) {
            room.last_cam_ui_push = Instant::now();
            dirty = true;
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
                    #[cfg(windows)]
                    if let Some(gpu) = s.gpu_sharer.as_ref() {
                        gpu.request_keyframe();
                    }
                    s.keyframe.store(true, Ordering::Relaxed);
                }
            }
            SignalEvent::Unsupported { peer_id } => {
                room.client
                    .send_signal(peer_id, json!({ "native": { "stop": true } }));
            }
            SignalEvent::TargetBitrate(bps) => {
                if let Some(s) = room.local_share.as_ref() {
                    #[cfg(windows)]
                    if let Some(gpu) = s.gpu_sharer.as_ref() {
                        gpu.set_bitrate(bps);
                    }
                    s.target_bitrate.store(bps, Ordering::Relaxed);
                }
            }
            SignalEvent::Connected { .. } | SignalEvent::Disconnected { .. } => {}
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
            MeshEvent::AudioData {
                peer_id,
                track: TrackKind::ScreenAudio,
                opus,
                rtp_time_48khz,
            } if room.watching_peer == Some(peer_id) => {
                if let Some(v) = room.voice.as_ref() {
                    v.push_screen_audio_opus(rtp_time_48khz, opus.to_vec());
                }
            }
            MeshEvent::Connected { peer_id } => {
                if room.watching_peer == Some(peer_id) && !room.received_video_frame {
                    room.last_video_stats = "Aguardando vídeo…".to_owned();
                    room.mesh.request_screen_keyframe(peer_id);
                    room.last_pli_at = Some(now);
                    dirty = true;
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
            MeshEvent::VideoData {
                peer_id,
                track: TrackKind::ScreenVideo,
                codec,
                ..
            } if room.watching_peer == Some(peer_id) && !room.received_video_frame => {
                let msg = format!("Codec não suportado ({codec:?})");
                if room.last_video_stats != msg {
                    room.last_video_stats = msg;
                    dirty = true;
                }
            }
            MeshEvent::VideoData {
                peer_id,
                track: TrackKind::Camera,
                codec: VideoCodec::H264,
                data,
                ..
            } => {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    room.cam_decoders.entry(peer_id)
                {
                    if let Ok(dec) = VideoDecoder::new() {
                        e.insert(dec);
                    }
                }
                if let Some(dec) = room.cam_decoders.get_mut(&peer_id) {
                    if let Some(rgb) = dec.decode(&data) {
                        room.cam_frames.insert(peer_id, Arc::new(rgb));
                        if room.last_cam_ui_push.elapsed() >= Duration::from_millis(80) {
                            room.last_cam_ui_push = Instant::now();
                            dirty = true;
                        }
                    }
                }
            }
            MeshEvent::KeyframeRequested {
                track: TrackKind::Camera,
                ..
            } => {
                if let Some(cam) = room.local_cam.as_ref() {
                    cam.keyframe.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }

    for ev in room.native_recv.poll(now) {
        match ev {
            NativeRecvEvent::Connected { peer_id } => {
                if room.watching_peer == Some(peer_id) && !room.received_video_frame {
                    room.last_video_stats = "Aguardando vídeo…".to_owned();
                    room.native_recv.request_keyframe(peer_id);
                    room.last_pli_at = Some(now);
                    dirty = true;
                }
            }
            NativeRecvEvent::Answer { peer_id, sdp } => {
                room.client.send_signal(
                    peer_id,
                    json!({ "native": { "description": { "type": "answer", "sdp": sdp } } }),
                );
            }
            NativeRecvEvent::LocalCandidate {
                peer_id,
                candidate,
                sdp_mid,
                sdp_mline_index,
            } => {
                room.client.send_signal(
                    peer_id,
                    json!({
                        "native": {
                            "role": "viewer",
                            "candidate": {
                                "candidate": candidate,
                                "sdpMid": sdp_mid,
                                "sdpMLineIndex": sdp_mline_index,
                            }
                        }
                    }),
                );
            }
            NativeRecvEvent::VideoFrame { peer_id, data, .. }
                if room.watching_peer == Some(peer_id) =>
            {
                dirty |= decode_and_show(room, &data, ui);
            }
            NativeRecvEvent::AudioPacket {
                peer_id,
                opus,
                rtp_time_48khz,
            } if room.watching_peer == Some(peer_id) => {
                if let Some(v) = room.voice.as_ref() {
                    v.push_screen_audio_opus(rtp_time_48khz, opus.to_vec());
                }
            }
            _ => {}
        }
    }

    // While waiting for the very first keyframe of a watched screen, periodically
    // re-request an RTCP PLI so an already-running stream sends an IDR right away.
    if let Some(pid) = room.watching_peer {
        if !room.received_video_frame
            && room
                .last_pli_at
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_millis(1500))
        {
            room.mesh.request_screen_keyframe(pid);
            room.native_recv.request_keyframe(pid);
            room.last_pli_at = Some(now);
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
    let backend = dec.backend_name();
    let mut stats_updated = false;
    if !room.received_video_frame {
        room.received_video_frame = true;
        room.last_video_stats = format!("{height}p · {backend}");
        room.fps_window_start = Instant::now();
        room.frame_counter = 0;
        stats_updated = true;
    }
    room.frame_counter += 1;
    let elapsed = room.fps_window_start.elapsed();
    if elapsed >= Duration::from_secs(1) {
        let fps = (room.frame_counter as f64 / elapsed.as_secs_f64()).round() as u32;
        room.last_video_stats = format!("{height}p · {fps} fps · {backend}");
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

fn sync_overlay(overlay: &OverlayService, config: &AppConfig, room: Option<&ActiveRoom>) {
    if !config.overlay_enabled {
        overlay.update(OverlayState::default());
        return;
    }
    let Some(room) = room else {
        overlay.update(OverlayState::default());
        return;
    };
    let mut people = Vec::new();
    if room.voice_joined {
        let self_photo = if !config.photo_data_url.is_empty() {
            decode_data_url_image(&config.photo_data_url, 180).map(Arc::new)
        } else {
            None
        };
        people.push(OverlayPerson {
            name: display_nick(config),
            speaking: room.local_speaking,
            muted: room.voice_muted || room.voice_deafened,
            photo: self_photo,
        });
    }
    for p in room.peers.values() {
        if !p.voice_in {
            continue;
        }
        let photo = if !p.photo.is_empty() {
            decode_data_url_image(&p.photo, 180).map(Arc::new)
        } else {
            None
        };
        people.push(OverlayPerson {
            name: p.display_name(),
            speaking: p.speaking,
            muted: p.voice_muted,
            photo,
        });
    }
    overlay.update(OverlayState {
        enabled: true,
        corner: OverlayCorner::parse(&config.overlay_corner),
        people,
    });
}

fn push_room_ui(
    ui: &Weak<MainWindow>,
    config: &AppConfig,
    overlay: &OverlayService,
    room: &ActiveRoom,
) {
    let mut empty_cache = HashMap::new();
    let mut empty_inflight = HashSet::new();
    let (dummy_tx, _) = mpsc::channel();
    push_room_ui_with_cache(
        ui,
        config,
        overlay,
        room,
        &mut empty_cache,
        &mut empty_inflight,
        &dummy_tx,
    );
}

fn push_room_ui_with_cache(
    ui: &Weak<MainWindow>,
    config: &AppConfig,
    overlay: &OverlayService,
    room: &ActiveRoom,
    image_cache: &mut HashMap<String, Option<DecodedImage>>,
    image_inflight: &mut HashSet<String>,
    cmd_tx: &Sender<AppCommand>,
) {
    sync_overlay(overlay, config, Some(room));
    let self_name = display_nick(config);
    let self_initial = first_char(&self_name);
    let sharing_self = room.local_share.is_some();

    let self_photo = if !config.photo_data_url.is_empty() {
        decode_data_url_image(&config.photo_data_url, 96)
    } else {
        None
    };
    let mut raw_peers = Vec::with_capacity(room.peers.len() + 1);
    raw_peers.push(RawPeerItem {
        id: room.my_id.unwrap_or(0) as i32,
        name: self_name,
        initial: self_initial,
        photo: self_photo,
        cam_frame: room.local_cam_frame.clone(),
        status: if sharing_self {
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
        }
        .to_owned(),
        in_voice: room.voice_joined,
        muted: room.voice_muted || room.voice_deafened,
        speaking: room.local_speaking,
        sharing: sharing_self,
        is_self: true,
        is_owner: room.my_id.is_some() && room.my_id == room.owner,
        volume_pct: 100,
    });

    let viewer_names: Vec<String> = room
        .peers
        .values()
        .filter(|p| p.watches_me)
        .map(PeerState::display_name)
        .collect();
    let share_viewers_count = viewer_names.len() as i32;
    let share_viewers_label = if viewer_names.is_empty() {
        String::new()
    } else if viewer_names.len() <= 2 {
        viewer_names.join(", ")
    } else {
        format!(
            "{} +{}",
            viewer_names[..2].join(", "),
            viewer_names.len() - 2
        )
    };
    let mut live_items = Vec::new();
    if sharing_self {
        let viewers_label = if !viewer_names.is_empty() {
            format!(
                "{}p · {} fps · {} assistindo ({})",
                config.quality.height, config.quality.fps, share_viewers_count, share_viewers_label
            )
        } else {
            format!(
                "{}p · {} fps · transmitindo para a sala",
                config.quality.height, config.quality.fps
            )
        };
        live_items.push(LiveScreenItem {
            peer_id: -1,
            label: SharedString::from("Sua tela"),
            info: SharedString::from(viewers_label),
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
        let vol = room.peer_volumes_pct.get(&p.id).copied().unwrap_or(100);
        let photo = if !p.photo.is_empty() {
            decode_data_url_image(&p.photo, 96)
        } else {
            None
        };
        raw_peers.push(RawPeerItem {
            id: p.id as i32,
            name: name.clone(),
            initial,
            photo,
            cam_frame: if p.cam_on {
                room.cam_frames.get(&p.id).cloned()
            } else {
                None
            },
            status: status.to_owned(),
            in_voice: p.voice_in,
            muted: p.voice_muted,
            speaking: p.speaking,
            sharing: p.sharing,
            is_self: false,
            is_owner: room.owner == Some(p.id),
            volume_pct: vol,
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

    let mut to_download: Vec<(String, String)> = Vec::new();
    let raw_chat: Vec<RawChatItem> = room
        .chat
        .iter()
        .map(|m| {
            let link_url = if m.system {
                String::new()
            } else {
                extract_first_url(&m.text).unwrap_or_default()
            };
            let mut img: Option<DecodedImage> = None;
            let mut text = m.text.clone();
            if !m.system && is_inline_image_url(&link_url) {
                let key = format!("url:{link_url}");
                if let Some(entry) = image_cache.get(&key) {
                    img = entry.clone();
                    if img.is_some() && text.trim() == link_url {
                        text.clear();
                    }
                } else if image_inflight.insert(key.clone()) {
                    to_download.push((key, link_url.clone()));
                }
            }
            RawChatItem {
                author: m.author_name.clone(),
                initial: first_char(&m.author_name),
                link_url: if img.is_some() {
                    String::new()
                } else {
                    link_url
                },
                text,
                time: String::new(),
                day_sep: String::new(),
                grouped: false,
                image: img,
                system: m.system,
                is_self: !m.system && m.author_id.is_some() && m.author_id == room.my_id,
            }
        })
        .collect();
    spawn_url_image_fetches(config, cmd_tx, to_download);

    let room_id = room.room_id.clone();
    let room_title = room.room_title.clone();
    let status = room.status.clone();
    let peer_count = (room.peers.len() + 1) as i32;
    let max_peers = room.max_peers as i32;
    let is_room_owner = room.my_id.is_some() && room.my_id == room.owner;
    let room_locked = room.locked;
    let share_has_audio = room.local_share.as_ref().is_some_and(|s| s.has_audio);
    let share_audio_muted = room
        .local_share
        .as_ref()
        .is_some_and(|s| s.audio_muted.load(Ordering::Relaxed));
    let voice_joined = room.voice_joined;
    let voice_muted = room.voice_muted;
    let voice_deafened = room.voice_deafened;
    let camera_on = room.local_cam.is_some();
    let ptt_active = room.ptt_active;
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
            let peer_items: Vec<PeerItem> =
                raw_peers.into_iter().map(RawPeerItem::into_slint).collect();
            let chat_items: Vec<ChatItem> =
                raw_chat.into_iter().map(RawChatItem::into_slint).collect();
            w.set_in_room(true);
            w.set_room_id(SharedString::from(room_id));
            w.set_room_title(SharedString::from(room_title));
            w.set_status_text(SharedString::from(status));
            w.set_peer_count(peer_count);
            w.set_max_peers(max_peers);
            w.set_is_room_owner(is_room_owner);
            w.set_room_locked(room_locked);
            w.set_voice_joined(voice_joined);
            w.set_voice_muted(voice_muted);
            w.set_voice_deafened(voice_deafened);
            w.set_camera_on(camera_on);
            w.set_ptt_active(ptt_active);
            w.set_sharing_screen(sharing_self);
            w.set_share_has_audio(share_has_audio);
            w.set_share_audio_muted(share_audio_muted);
            w.set_share_viewers_count(share_viewers_count);
            w.set_share_viewers_label(SharedString::from(share_viewers_label));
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

fn apply_session_token(ui: &Weak<MainWindow>, state: &mut EngineState, raw: &str) {
    let clean = raw
        .trim()
        .strip_prefix("cpx_sessao=")
        .unwrap_or(raw.trim())
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    if clean.len() < 16 {
        show_toast(
            ui,
            &mut state.toast_expires,
            "Token de sessão inválido. Cole o valor do cookie cpx_sessao.",
        );
        return;
    }

    let api = ApiClient::with_session(
        &state.config.server_url,
        &state.config.device_key,
        Some(clean),
    );
    match api.fetch_me() {
        Ok(Some(user)) => {
            state.config.session_token = clean.to_owned();
            if !user.nick.trim().is_empty() {
                state.config.nick = user.nick.trim().to_owned();
            }
            let _ = state.config.save(&default_config_path());
            let uname = user.username.clone().unwrap_or_default();
            let display_who = if !uname.is_empty() {
                format!("@{uname}")
            } else {
                display_nick(&state.config)
            };
            let nick_s = SharedString::from(display_nick(&state.config));
            let init_s = SharedString::from(first_char(&display_nick(&state.config)));
            let uname_s = SharedString::from(&uname);
            state.account = Some(user);

            let ui_c = ui.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ui_c.upgrade() {
                    w.set_signed_in(true);
                    w.set_google_login_pending(false);
                    w.set_account_username(uname_s.clone());
                    w.set_username_draft(uname_s);
                    w.set_nick(nick_s);
                    w.set_nick_initial(init_s);
                }
            });

            refresh_lobby_and_groups(ui, state);
            show_toast(
                ui,
                &mut state.toast_expires,
                &format!("Conectado como {display_who}!"),
            );
        }
        Ok(None) => {
            show_toast(
                ui,
                &mut state.toast_expires,
                "Sessão inválida ou expirada. Faça login novamente com o Google.",
            );
        }
        Err(e) => {
            show_toast(
                ui,
                &mut state.toast_expires,
                &format!("Não deu para validar a sessão: {e}"),
            );
        }
    }
}

fn refresh_dm_ui(ui: &Weak<MainWindow>, state: &mut EngineState) {
    let Some(fid) = state.active_dm_friend else {
        return;
    };
    let my_id = state.account.as_ref().map(|u| u.id).unwrap_or(-1);
    let api = api_client(&state.config);
    let Ok(msgs) = api.fetch_dm(fid) else {
        return;
    };
    let mut raw_items: Vec<RawChatItem> = Vec::with_capacity(msgs.len());
    let mut to_download: Vec<(String, String)> = Vec::new();
    let mut prev_day: i64 = -1;
    for m in msgs {
        let day = local_day_number(m.em);
        let day_sep = if day > 0 && day != prev_day {
            prev_day = day;
            format_day_label(m.em)
        } else {
            String::new()
        };
        let link_url = extract_first_url(&m.texto).unwrap_or_default();
        let mut img: Option<DecodedImage> = None;
        let mut text = m.texto;
        if is_inline_image_url(&link_url) {
            let key = format!("url:{link_url}");
            if let Some(entry) = state.image_cache.get(&key) {
                img = entry.clone();
                if img.is_some() && text.trim() == link_url {
                    text.clear();
                }
            } else if state.image_inflight.insert(key.clone()) {
                to_download.push((key, link_url.clone()));
            }
        }
        raw_items.push(RawChatItem {
            author: String::new(),
            initial: String::new(),
            text,
            time: format_time_hhmm(m.em),
            day_sep,
            grouped: false,
            link_url: if img.is_some() {
                String::new()
            } else {
                link_url
            },
            image: img,
            system: false,
            is_self: m.de == my_id,
        });
    }
    spawn_url_image_fetches(&state.config, &state.cmd_tx, to_download);
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            let items: Vec<ChatItem> = raw_items.into_iter().map(RawChatItem::into_slint).collect();
            w.set_dm_messages(ModelRc::new(VecModel::from(items)));
        }
    });
}

fn is_inline_image_url(url: &str) -> bool {
    if url.is_empty() {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    let path = lower.split('?').next().unwrap_or(&lower);
    path.ends_with(".gif")
        || path.ends_with(".png")
        || path.ends_with(".jpg")
        || path.ends_with(".jpeg")
        || path.ends_with(".webp")
        || lower.contains("tenor.com/")
        || lower.contains("giphy.com/")
        || lower.contains("klipy.com/")
}

fn spawn_url_image_fetches(
    config: &AppConfig,
    cmd_tx: &Sender<AppCommand>,
    to_download: Vec<(String, String)>,
) {
    if to_download.is_empty() {
        return;
    }
    let api_dl = api_client(config);
    let tx = cmd_tx.clone();
    let _ = std::thread::Builder::new()
        .name("cpx-chat-img".to_owned())
        .spawn(move || {
            for (key, url) in to_download.into_iter().take(8) {
                let decoded = api_dl
                    .fetch_url_bytes(&url)
                    .ok()
                    .and_then(|b| decode_image_bytes(&b, 380));
                let _ = tx.send(AppCommand::ImageCached {
                    key,
                    image: decoded,
                });
            }
        });
}

fn push_custom_sounds_ui(ui: &Weak<MainWindow>, config: &AppConfig, hotkeys: &HotkeyService) {
    let mut hk = HotkeyConfig::from_strings(
        &config.voice.ptt_key,
        &config.voice.mute_shortcut,
        &config.voice.deafen_shortcut,
    );
    hk.sound_shortcuts = config
        .soundpad_sounds
        .iter()
        .map(|s| crate::hotkeys::Shortcut::parse(&s.shortcut))
        .collect();
    hotkeys.update(hk);

    let items: Vec<(String, String, i32, String)> = config
        .soundpad_sounds
        .iter()
        .map(|s| {
            (
                s.id.clone(),
                s.name.clone(),
                i32::from(s.volume_pct),
                s.shortcut.clone(),
            )
        })
        .collect();
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            let model: Vec<CustomSoundItem> = items
                .into_iter()
                .map(|(id, name, volume_pct, shortcut)| CustomSoundItem {
                    id: SharedString::from(id),
                    name: SharedString::from(name),
                    volume_pct,
                    shortcut: SharedString::from(shortcut),
                })
                .collect();
            w.set_custom_sounds(ModelRc::new(VecModel::from(model)));
        }
    });
}

fn play_soundpad_by_id(ui: &Weak<MainWindow>, state: &mut EngineState, id: &str) {
    let Some(r) = state.room.as_mut() else {
        return;
    };
    let Some(v) = r.voice.as_ref() else {
        show_toast(
            ui,
            &mut state.toast_expires,
            "Entre na voz para tocar sons no soundpad.",
        );
        return;
    };
    if let Some(saved) = state.config.soundpad_sounds.iter().find(|s| s.id == id) {
        match load_saved_sound_samples(saved) {
            Ok(samples) => {
                let gain = (f32::from(saved.volume_pct.clamp(10, 200))) / 100.0;
                v.play_soundpad(samples, gain);
                r.client.broadcast_signal(json!({ "sound": saved.name }));
                show_toast(
                    ui,
                    &mut state.toast_expires,
                    &format!("🔊 Soundpad: {}", saved.name),
                );
            }
            Err(err) => {
                show_toast(ui, &mut state.toast_expires, &err);
            }
        }
        return;
    }
    let clip = synth_soundpad_clip(id);
    if !clip.is_empty() {
        let label = match id {
            "buzina" => "Buzina",
            "vitoria" => "Vitória",
            "derrota" => "Derrota",
            "moeda" => "Moeda",
            "alarme" => "Alarme",
            "ping" => "Ping",
            other => other,
        };
        v.play_soundpad(clip, 0.85);
        r.client.broadcast_signal(json!({ "sound": label }));
    }
}

fn build_report_body(
    config: &AppConfig,
    account: Option<&AccountUser>,
    room: &ActiveRoom,
    peer_id: u64,
    reason: &str,
    note: &str,
) -> String {
    let target = room.peers.get(&peer_id);
    let who = target
        .map(PeerState::display_name)
        .unwrap_or_else(|| format!("Participante {peer_id}"));
    let sharing_tag = if target.is_some_and(|p| p.sharing) {
        ", compartilhando a tela"
    } else {
        ""
    };
    let reporter_handle = account
        .and_then(|u| u.username.as_deref())
        .filter(|u| !u.is_empty())
        .map(|u| format!(" (@{u})"))
        .unwrap_or_default();
    let note_clean = if note.trim().is_empty() {
        "(não escrito)"
    } else {
        note.trim()
    };
    format!(
        "Motivo: {reason}\nQuem: {who} (participante {peer_id}{sharing_tag})\nSala: {}/room/{}\nQuem denuncia: {}{reporter_handle}\n\nO que aconteceu:\n{note_clean}\n\nSe tiver um print, anexe a este e-mail.",
        config.server_url.trim_end_matches('/'),
        room.room_id,
        display_nick(config),
    )
}

fn url_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn refresh_lobby_and_groups(ui: &Weak<MainWindow>, state: &mut EngineState) {
    let api = api_client(&state.config);

    // Sync signed-in Google account and account friends when a session token is present
    if !state.config.session_token.is_empty() {
        match api.fetch_me() {
            Ok(Some(user)) => {
                let first_sync = state.account.is_none();
                let uname = user.username.clone().unwrap_or_default();
                let uname_s = SharedString::from(&uname);
                state.account = Some(user);
                if let Ok(resp) = api.fetch_account_friends() {
                    state.account_friends = resp.amigos;
                    state.pending_received = resp.recebidos;
                    state.pending_sent = resp.enviados;
                }
                let ui_c = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_signed_in(true);
                        w.set_account_username(uname_s.clone());
                        if first_sync {
                            w.set_username_draft(uname_s);
                        }
                    }
                });
            }
            Ok(None) => {
                state.account = None;
                state.account_friends.clear();
                state.pending_received.clear();
                state.pending_sent.clear();
                let ui_c = ui.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ui_c.upgrade() {
                        w.set_signed_in(false);
                        w.set_account_username(SharedString::new());
                    }
                });
            }
            Err(_) => {
                // Keep cached account state on transient network failure
            }
        }
    } else {
        state.account = None;
        state.account_friends.clear();
        state.pending_received.clear();
        state.pending_sent.clear();
    }

    let mut room_ids: Vec<String> = state
        .config
        .saved_rooms
        .iter()
        .map(|r| r.id.clone())
        .collect();
    if let Ok(groups) = api.fetch_groups() {
        for g in &groups {
            for s in &g.salas {
                room_ids.push(s.id.clone());
            }
        }
        state.groups = groups;
    }
    state.last_room_counts = api.fetch_room_counts(&room_ids).unwrap_or_default();
    let friend_codes: Vec<String> = state
        .config
        .friends
        .iter()
        .map(|f| f.code.clone())
        .collect();
    state.last_where_map = api.fetch_friends(&friend_codes).unwrap_or_default();

    push_lobby_ui(ui, state);
}

fn push_lobby_ui(ui: &Weak<MainWindow>, state: &EngineState) {
    let q = state.search_query.as_str();
    let matches_q = |haystack: &str| q.is_empty() || haystack.to_lowercase().contains(q);

    let rooms: Vec<SavedRoomItem> = state
        .config
        .saved_rooms
        .iter()
        .filter(|r| matches_q(&r.name) || matches_q(&r.id))
        .map(|r| SavedRoomItem {
            id: SharedString::from(&r.id),
            name: SharedString::from(&r.name),
            initial: SharedString::from(first_char(&r.name)),
            count: state.last_room_counts.get(&r.id).copied().unwrap_or(0) as i32,
        })
        .collect();

    // Merge Google account friends first (with live online/room/unread DM info),
    // then local friend-code friends.
    let mut friends: Vec<FriendItem> = Vec::new();
    for f in &state.account_friends {
        let handle = f
            .username
            .as_deref()
            .filter(|u| !u.is_empty())
            .map(|u| format!("@{u}"))
            .unwrap_or_default();
        let label = if !f.nick.trim().is_empty() {
            f.nick.trim().to_owned()
        } else if !handle.is_empty() {
            handle.clone()
        } else {
            format!("Amigo #{}", f.id)
        };
        let room_str = f.sala.as_deref().unwrap_or("");
        if !matches_q(&label) && !matches_q(&handle) && !matches_q(room_str) {
            continue;
        }
        let last_msg = f
            .ultima_msg
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(|m| {
                if f.ultima_minha {
                    format!("Você: {m}")
                } else {
                    m.to_owned()
                }
            })
            .unwrap_or_default();
        let in_call = !room_str.is_empty();
        friends.push(FriendItem {
            account_id: f.id as i32,
            code: SharedString::from(handle),
            label: SharedString::from(&label),
            initial: SharedString::from(first_char(&label)),
            online: f.online || in_call,
            in_call,
            room: SharedString::from(room_str),
            last_msg: SharedString::from(last_msg),
            unread: f.nao_lidas as i32,
        });
    }

    for f in &state.config.friends {
        let online = state.last_where_map.get(&f.code).and_then(|o| o.as_ref());
        let label = online
            .map(|o| o.nick.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&f.label);
        let code_fmt = cpx_core::format_friend_code(&f.code);
        let shown = if label.is_empty() {
            code_fmt.as_str()
        } else {
            label
        };
        let room_str = online.map(|o| o.room.as_str()).unwrap_or("");
        if !matches_q(shown) && !matches_q(&code_fmt) && !matches_q(room_str) {
            continue;
        }
        let in_call = !room_str.is_empty();
        friends.push(FriendItem {
            account_id: -1,
            code: SharedString::from(&code_fmt),
            label: SharedString::from(label),
            initial: SharedString::from(first_char(shown)),
            online: online.is_some(),
            in_call,
            room: SharedString::from(room_str),
            last_msg: SharedString::new(),
            unread: 0,
        });
    }

    // Sort: in-call first, then online, then unread DMs, then alphabetical
    friends.sort_by(|a, b| {
        b.in_call
            .cmp(&a.in_call)
            .then_with(|| b.online.cmp(&a.online))
            .then_with(|| b.unread.cmp(&a.unread))
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
    });

    let received_count = state.pending_received.len() as i32;
    let mut pending: Vec<PendingRequestItem> =
        Vec::with_capacity(state.pending_received.len() + state.pending_sent.len());
    for u in &state.pending_received {
        let uname = u.username.as_deref().unwrap_or("");
        let shown = if !u.nick.trim().is_empty() {
            u.nick.trim()
        } else {
            uname
        };
        pending.push(PendingRequestItem {
            user_id: u.id as i32,
            username: SharedString::from(uname),
            nick: SharedString::from(u.nick.trim()),
            initial: SharedString::from(first_char(shown)),
            received: true,
        });
    }
    for u in &state.pending_sent {
        let uname = u.username.as_deref().unwrap_or("");
        let shown = if !u.nick.trim().is_empty() {
            u.nick.trim()
        } else {
            uname
        };
        pending.push(PendingRequestItem {
            user_id: u.id as i32,
            username: SharedString::from(uname),
            nick: SharedString::from(u.nick.trim()),
            initial: SharedString::from(first_char(shown)),
            received: false,
        });
    }

    let raw_groups: Vec<RawGroupItem> = state
        .groups
        .iter()
        .map(|g| {
            let active: u32 = g
                .salas
                .iter()
                .map(|s| state.last_room_counts.get(&s.id).copied().unwrap_or(0))
                .sum();
            let icon = if !g.icone.is_empty() {
                decode_data_url_image(&g.icone, 96)
            } else {
                None
            };
            RawGroupItem {
                id: g.id as i32,
                name: g.nome.clone(),
                initial: first_char(&g.nome),
                icon,
                invite: g.convite.clone(),
                is_owner: g.dono,
                members: g.membros as i32,
                active_count: active as i32,
            }
        })
        .collect();

    let nick_initial = SharedString::from(first_char(&display_nick(&state.config)));
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            let group_items: Vec<GroupItem> = raw_groups
                .into_iter()
                .map(RawGroupItem::into_slint)
                .collect();
            w.set_nick_initial(nick_initial);
            w.set_saved_rooms(ModelRc::new(VecModel::from(rooms)));
            w.set_friends(ModelRc::new(VecModel::from(friends)));
            w.set_pending_requests(ModelRc::new(VecModel::from(pending)));
            w.set_received_requests_count(received_count);
            w.set_groups(ModelRc::new(VecModel::from(group_items)));
        }
    });
}

fn refresh_active_group_ui(ui: &Weak<MainWindow>, state: &mut EngineState) {
    let Some(gid) = state.active_group_id else {
        return;
    };
    let Some(group) = state.groups.iter().find(|g| g.id == gid).cloned() else {
        return;
    };
    let api = api_client(&state.config);
    if let Ok(detail) = api.fetch_group_detail(gid) {
        state.group_members_cache.insert(gid, detail.membros);
    }
    let now_map = api.fetch_group_now(gid).unwrap_or_default();
    let messages = api
        .fetch_group_messages(gid, state.active_channel_id)
        .unwrap_or_default();

    let channels: Vec<GroupChannelItem> = group
        .canais
        .iter()
        .map(|c| GroupChannelItem {
            id: c.id as i32,
            name: SharedString::from(&c.nome),
        })
        .collect();
    let active_ch_id = state
        .active_channel_id
        .or_else(|| group.canais.first().map(|c| c.id))
        .unwrap_or(-1);
    let active_ch_name = group
        .canais
        .iter()
        .find(|c| c.id == active_ch_id)
        .map(|c| c.nome.clone())
        .unwrap_or_else(|| "geral".to_owned());

    let mut room_people: Vec<GroupRoomPersonItem> = Vec::new();
    let mut member_room_name: HashMap<i64, String> = HashMap::new();
    let rooms: Vec<GroupRoomItem> = group
        .salas
        .iter()
        .map(|s| {
            let people = now_map.salas.get(&s.id);
            let count = people.map(Vec::len).unwrap_or(0) as i32;
            if let Some(list) = people {
                for p in list {
                    let nick = if p.nick.trim().is_empty() {
                        "Alguém"
                    } else {
                        p.nick.trim()
                    };
                    room_people.push(GroupRoomPersonItem {
                        room_id: SharedString::from(&s.id),
                        nick: SharedString::from(nick),
                        initial: SharedString::from(first_char(nick)),
                    });
                    if let Some(mid) = p.membro {
                        member_room_name.insert(mid, s.nome.clone());
                    }
                }
            }
            GroupRoomItem {
                id: SharedString::from(&s.id),
                name: SharedString::from(&s.nome),
                count,
            }
        })
        .collect();

    let online_set: HashSet<i64> = now_map.online.iter().copied().collect();
    let mut members: Vec<GroupMemberItem> = Vec::new();
    let mut online_count: i32 = 0;
    let mut offline_count: i32 = 0;
    if let Some(cached_members) = state.group_members_cache.get(&gid) {
        for mem in cached_members {
            let rname = member_room_name.get(&mem.id).cloned().unwrap_or_default();
            let is_online = online_set.contains(&mem.id) || !rname.is_empty();
            if is_online {
                online_count += 1;
            } else {
                offline_count += 1;
            }
            let shown_nick = if mem.nick.trim().is_empty() {
                mem.usuario.as_deref().unwrap_or("Membro")
            } else {
                mem.nick.trim()
            };
            members.push(GroupMemberItem {
                id: mem.id as i32,
                nick: SharedString::from(shown_nick),
                username: SharedString::from(mem.usuario.as_deref().unwrap_or("")),
                initial: SharedString::from(first_char(shown_nick)),
                online: is_online,
                is_owner: mem.dono,
                room_name: SharedString::from(rname),
            });
        }
    }

    enum ImageFetchTarget {
        GroupImage(i64, i64),
        Url(String),
    }

    let mut raw_chat: Vec<RawChatItem> = Vec::with_capacity(messages.len());
    let mut to_download: Vec<(String, ImageFetchTarget)> = Vec::new();
    let mut prev_day: i64 = -1;
    let mut prev_author: String = String::new();
    let mut prev_secs: i64 = 0;

    for m in messages {
        let author = if m.nick.trim().is_empty() {
            "Alguém".to_owned()
        } else {
            m.nick.trim().to_owned()
        };
        let initial = first_char(&author);
        let secs = normalize_unix_secs(m.em);
        let day = local_day_number(m.em);
        let day_sep = if day > 0 && day != prev_day {
            prev_day = day;
            format_day_label(m.em)
        } else {
            String::new()
        };
        let grouped = day_sep.is_empty()
            && !prev_author.is_empty()
            && prev_author == author
            && (secs == 0 || prev_secs == 0 || (secs - prev_secs).abs() <= 300);
        prev_author = author.clone();
        prev_secs = secs;

        let mut cached_img: Option<DecodedImage> = None;
        let mut fallback_text = m.texto.clone();

        if m.imagem {
            let key = format!("g:{gid}:img:{}", m.id);
            if let Some(entry) = state.image_cache.get(&key) {
                cached_img = entry.clone();
                if cached_img.is_none() && fallback_text.is_empty() {
                    fallback_text = "[Imagem indisponível]".to_owned();
                }
            } else {
                if fallback_text.is_empty() {
                    fallback_text = "Carregando imagem…".to_owned();
                }
                if state.image_inflight.insert(key.clone()) {
                    to_download.push((key, ImageFetchTarget::GroupImage(gid, m.id)));
                }
            }
        } else if !m.gif.is_empty() {
            let key = format!("url:{}", m.gif);
            if let Some(entry) = state.image_cache.get(&key) {
                cached_img = entry.clone();
                if cached_img.is_none() && fallback_text.is_empty() {
                    fallback_text = "[GIF]".to_owned();
                }
            } else {
                if fallback_text.is_empty() {
                    fallback_text = "Carregando GIF…".to_owned();
                }
                if state.image_inflight.insert(key.clone()) {
                    to_download.push((key, ImageFetchTarget::Url(m.gif.clone())));
                }
            }
        }

        let link_url = extract_first_url(&m.texto).unwrap_or_default();
        raw_chat.push(RawChatItem {
            author,
            initial,
            text: fallback_text,
            time: format_time_hhmm(m.em),
            day_sep,
            grouped,
            link_url,
            image: cached_img,
            system: false,
            is_self: m.voce,
        });
    }

    // Download missing group images / GIFs asynchronously so the channel never blocks.
    if !to_download.is_empty() {
        let tx = state.cmd_tx.clone();
        let api_dl = api.clone();
        let _ = std::thread::Builder::new()
            .name("cpx-img-fetch".to_owned())
            .spawn(move || {
                for (key, target) in to_download.into_iter().take(12) {
                    let bytes = match target {
                        ImageFetchTarget::GroupImage(g_id, msg_id) => {
                            api_dl.fetch_group_image_bytes(g_id, msg_id).ok()
                        }
                        ImageFetchTarget::Url(u) => api_dl.fetch_url_bytes(&u).ok(),
                    };
                    let decoded = bytes.and_then(|b| decode_image_bytes(&b, 420));
                    let _ = tx.send(AppCommand::ImageCached {
                        key,
                        image: decoded,
                    });
                }
            });
    }

    let g_name = SharedString::from(&group.nome);
    let g_invite = SharedString::from(&group.convite);
    let g_owner = group.dono;
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            let chat_items: Vec<ChatItem> =
                raw_chat.into_iter().map(RawChatItem::into_slint).collect();
            w.set_active_group_id(gid as i32);
            w.set_active_group_name(g_name);
            w.set_active_group_invite(g_invite);
            w.set_active_group_owner(g_owner);
            w.set_active_channel_id(active_ch_id as i32);
            w.set_active_channel_name(SharedString::from(active_ch_name));
            w.set_group_channels(ModelRc::new(VecModel::from(channels)));
            w.set_group_rooms(ModelRc::new(VecModel::from(rooms)));
            w.set_group_room_people(ModelRc::new(VecModel::from(room_people)));
            w.set_group_members(ModelRc::new(VecModel::from(members)));
            w.set_group_online_count(online_count);
            w.set_group_offline_count(offline_count);
            w.set_group_messages(ModelRc::new(VecModel::from(chat_items)));
        }
    });
}

fn show_toast(ui: &Weak<MainWindow>, toast_expires: &mut Option<Instant>, message: &str) {
    *toast_expires = Some(Instant::now() + TOAST_TTL);
    let text = SharedString::from(message);
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            w.set_toast_text(text);
        }
    });
}

fn push_self_profile_ui(ui: &Weak<MainWindow>, config: &AppConfig) {
    let decoded = if !config.photo_data_url.is_empty() {
        decode_data_url_image(&config.photo_data_url, 160)
    } else {
        None
    };
    let banner_hex = config.banner_color.clone();
    let banner_rgb = parse_hex_rgb(&banner_hex);
    let ui_c = ui.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ui_c.upgrade() {
            match decoded {
                Some(img) => {
                    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        &img.rgba, img.width, img.height,
                    );
                    w.set_self_has_photo(true);
                    w.set_self_photo(Image::from_rgba8(buf));
                }
                None => {
                    w.set_self_has_photo(false);
                    w.set_self_photo(Image::default());
                }
            }
            w.set_banner_hex(SharedString::from(banner_hex));
            if let Some((r, g, b)) = banner_rgb {
                w.set_banner_color(slint::Color::from_rgb_u8(r, g, b));
            }
        }
    });
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() != 6 {
        return None;
    }
    Some((
        u8::from_str_radix(&clean[0..2], 16).ok()?,
        u8::from_str_radix(&clean[2..4], 16).ok()?,
        u8::from_str_radix(&clean[4..6], 16).ok()?,
    ))
}

fn profile_from(config: &AppConfig) -> PeerProfile {
    PeerProfile {
        nick: display_nick(config),
        photo: config.photo_data_url.clone(),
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

/// Extracts a group invite code from `https://.../ ?convite=abc123def456` or raw 12-hex code.
fn extract_group_invite_code(raw: &str) -> Option<String> {
    if let Some((_, tail)) = raw.split_once("convite=") {
        let code: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !code.is_empty() {
            return Some(code);
        }
    }
    if !raw.contains('/') && raw.len() == 12 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(raw.to_owned());
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_group_invites_and_room_links() {
        assert_eq!(
            extract_group_invite_code("https://cpx-call.fly.dev/?convite=a1b2c3d4e5f6"),
            Some("a1b2c3d4e5f6".to_owned())
        );
        assert_eq!(
            extract_group_invite_code("a1b2c3d4e5f6"),
            Some("a1b2c3d4e5f6".to_owned())
        );
        assert_eq!(
            extract_group_invite_code("https://cpx-call.fly.dev/room/churrasco"),
            None
        );
        assert_eq!(
            extract_room_id("https://cpx-call.fly.dev/room/churrasco/"),
            "churrasco"
        );
    }
}
