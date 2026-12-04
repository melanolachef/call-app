//! Tauri bridge for native screen sharing (phase 1, step 3): connects the
//! Windows GPU capture/H.264 encoder (`crate::share::Sharer`) with the pure
//! Rust WebRTC sender (`cpx_rtc::ShareSession`) and exposes commands for the
//! room page (`static/room/compartilhar.js` / `webrtc.js`).
//!
//! Encoder control events (`RequestKeyframe` and `TargetBitrate`) stay
//! completely inside Rust so they never cross the WebView boundary. Only
//! WebRTC signaling (`offer`, `candidate`, `connected`, `disconnected`,
//! `unsupported`) is forwarded to `window.cpxDesktop.nativeShareEvent(...)`.

use std::sync::{Arc, Mutex};

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
use cpx_rtc::{ShareConfig, ShareSession};
use cpx_rtc::{SignalEvent, TurnServer};
use tauri::{AppHandle, Manager, Runtime, State, WebviewWindow};

#[cfg(windows)]
use crate::share::audio::{audio_target_for, AudioCapturer};
#[cfg(windows)]
use crate::share::{CaptureTarget, Config, Sharer, SharerControl};

#[cfg(windows)]
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
struct ActiveShare {
    session_id: u64,
    target: CaptureTarget,
    target_height: u32,
    fps: u32,
    audio_enabled: bool,
    audio_muted: Arc<AtomicBool>,
    // Declared BEFORE `session` so Rust drops `Sharer` (GPU capture thread)
    // and `AudioCapturer` (WASAPI thread) before closing `ShareSession`.
    sharer: Option<Sharer>,
    audio: Option<AudioCapturer>,
    control: Arc<Mutex<Option<SharerControl>>>,
    session: ShareSession,
}

#[cfg(not(windows))]
struct ActiveShare;

/// Managed Tauri state holding the currently running native share, if any.
#[derive(Default)]
pub struct NativeShare {
    inner: Arc<Mutex<Option<ActiveShare>>>,
}

impl NativeShare {
    /// Stops any running native share cleanly (called on app quit).
    pub fn stop(&self) {
        let old = self.inner.lock().ok().and_then(|mut g| g.take());
        drop(old);
    }
}

/// Sanitized quality/network options parsed from the page's JSON payload.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShareOptions {
    source_id: Option<String>,
    audio: bool,
    height: u32,
    fps: u32,
    bitrate: u32,
    min_bitrate: u32,
    max_bitrate: u32,
    stun_servers: Vec<String>,
    turn_servers: Vec<TurnServer>,
}

fn parse_options(value: &serde_json::Value) -> ShareOptions {
    let source_id = value
        .get("sourceId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let audio = value.get("audio").and_then(|v| v.as_bool()).unwrap_or(true);
    let u32_field = |key: &str, default: u32| -> u32 {
        value
            .get(key)
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(default)
    };
    let height = (u32_field("height", 720).clamp(240, 2160) / 2) * 2;
    let fps = u32_field("fps", 30).clamp(5, 120);
    let min_bitrate = u32_field("minBitrate", 400_000).clamp(100_000, 10_000_000);
    let max_bitrate = u32_field("maxBitrate", 2_500_000).clamp(min_bitrate, 20_000_000);
    let bitrate = u32_field("bitrate", max_bitrate).clamp(min_bitrate, max_bitrate);
    let stun_servers = value
        .get("stunServers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .take(8)
                .collect()
        })
        .unwrap_or_default();
    let turn_servers = value
        .get("turnServers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    Some(TurnServer {
                        url: v.get("url")?.as_str()?.to_owned(),
                        username: v.get("username")?.as_str()?.to_owned(),
                        credential: v.get("credential")?.as_str()?.to_owned(),
                    })
                })
                .take(4)
                .collect()
        })
        .unwrap_or_default();
    ShareOptions {
        source_id,
        audio,
        height,
        fps,
        bitrate,
        min_bitrate,
        max_bitrate,
        stun_servers,
        turn_servers,
    }
}

/// Converts outbound signaling events into JSON for `cpxDesktop.nativeShareEvent`.
/// Encoder control events (`RequestKeyframe`, `TargetBitrate`) return `None`
/// because they are handled directly in Rust.
#[cfg_attr(not(windows), allow(dead_code))]
fn event_to_json(session_id: u64, event: SignalEvent) -> Option<serde_json::Value> {
    match event {
        SignalEvent::Offer { peer_id, sdp } => Some(serde_json::json!({
            "sessionId": session_id,
            "kind": "offer",
            "peerId": peer_id,
            "sdp": sdp,
        })),
        SignalEvent::LocalCandidate {
            peer_id,
            candidate,
            sdp_mid,
            sdp_mline_index,
        } => Some(serde_json::json!({
            "sessionId": session_id,
            "kind": "candidate",
            "peerId": peer_id,
            "candidate": {
                "candidate": candidate,
                "sdpMid": sdp_mid,
                "sdpMLineIndex": sdp_mline_index,
            },
        })),
        SignalEvent::Connected { peer_id } => Some(serde_json::json!({
            "sessionId": session_id,
            "kind": "connected",
            "peerId": peer_id,
        })),
        SignalEvent::Disconnected { peer_id } => Some(serde_json::json!({
            "sessionId": session_id,
            "kind": "disconnected",
            "peerId": peer_id,
        })),
        SignalEvent::Unsupported { peer_id } => Some(serde_json::json!({
            "sessionId": session_id,
            "kind": "unsupported",
            "peerId": peer_id,
        })),
        SignalEvent::RequestKeyframe | SignalEvent::TargetBitrate(_) => None,
    }
}

#[cfg(windows)]
fn deliver_event<R: Runtime>(window: &WebviewWindow<R>, payload: &serde_json::Value) {
    if let Ok(json) = serde_json::to_string(payload) {
        let _ = window.eval(format!(
            "window.cpxDesktop && window.cpxDesktop.nativeShareEvent && window.cpxDesktop.nativeShareEvent({json})"
        ));
    }
}

/// Reports whether this build supports native GPU screen sharing.
#[tauri::command]
pub fn native_share_available() -> bool {
    cfg!(windows)
}

/// Lists open windows and connected monitors with live BMP thumbnails for the
/// in-app Discord-style picker. Runs on a blocking thread so GDI/PrintWindow
/// never stalls the WebView.
#[tauri::command]
pub async fn native_share_list_sources() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| crate::share::sources::list_sources().to_json())
        .await
        .map_err(|err| format!("não deu para listar as telas: {err}"))
}

/// Starts GPU capture + H.264 encoding of the primary monitor and a `str0m`
/// WebRTC session. Returns `{ sessionId, encoder, width, height }`.
#[tauri::command]
pub async fn native_share_start<R: Runtime>(
    window: WebviewWindow<R>,
    options: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let opts = parse_options(&options);
    #[cfg(windows)]
    {
        let inner = window.app_handle().state::<NativeShare>().inner.clone();
        tauri::async_runtime::spawn_blocking(move || start_windows(window, inner, opts))
            .await
            .map_err(|err| format!("não deu para iniciar a captura nativa: {err}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (window, opts);
        Err("captura nativa só está disponível no app para Windows".to_owned())
    }
}

#[cfg(windows)]
fn start_windows<R: Runtime>(
    window: WebviewWindow<R>,
    inner: Arc<Mutex<Option<ActiveShare>>>,
    opts: ShareOptions,
) -> Result<serde_json::Value, String> {
    // Stop any previous share outside the lock so threads join cleanly.
    let previous = inner
        .lock()
        .map_err(|_| "estado de captura indisponível".to_owned())?
        .take();
    drop(previous);

    let session_id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed) + 1;
    let control: Arc<Mutex<Option<SharerControl>>> = Arc::new(Mutex::new(None));
    let event_control = control.clone();
    let event_window = window.clone();

    let session = ShareSession::start(
        ShareConfig {
            initial_bitrate: opts.bitrate,
            min_bitrate: opts.min_bitrate,
            max_bitrate: opts.max_bitrate,
            enable_audio: opts.audio,
            stun_servers: opts.stun_servers,
            turn_servers: opts.turn_servers,
            host_ip: None,
        },
        move |event| match event {
            SignalEvent::RequestKeyframe => {
                if let Some(ctrl) = event_control.lock().ok().and_then(|g| g.clone()) {
                    ctrl.request_keyframe();
                }
            }
            SignalEvent::TargetBitrate(bps) => {
                if let Some(ctrl) = event_control.lock().ok().and_then(|g| g.clone()) {
                    ctrl.set_bitrate(bps);
                }
            }
            other => {
                if let Some(payload) = event_to_json(session_id, other) {
                    deliver_event(&event_window, &payload);
                }
            }
        },
    )?;

    let target = CaptureTarget::parse(opts.source_id.as_deref());
    let pusher = session.frame_pusher();
    let sharer = Sharer::start(
        Config {
            width: 0, // fit monitor or window aspect ratio to target height without upscaling
            height: opts.height,
            fps: opts.fps,
            bitrate: opts.bitrate,
            target,
        },
        move |unit| {
            pusher.push(unit.into_frame(Instant::now()));
        },
    )?;

    let audio_muted = Arc::new(AtomicBool::new(false));
    let mut audio_error: Option<String> = None;
    let audio = if opts.audio {
        let audio_pusher = session.audio_pusher();
        match AudioCapturer::start(audio_target_for(target), audio_muted.clone(), move |pkt| {
            audio_pusher.push(pkt);
        }) {
            Ok(cap) => Some(cap),
            Err(err) => {
                audio_error = Some(err);
                None
            }
        }
    } else {
        None
    };
    let audio_enabled = audio.is_some();

    if let Ok(mut slot) = control.lock() {
        *slot = Some(sharer.control());
    }
    let encoder = sharer.encoder_name().to_owned();
    let (width, height) = sharer.dimensions();

    let mut guard = inner
        .lock()
        .map_err(|_| "estado de captura indisponível".to_owned())?;
    *guard = Some(ActiveShare {
        session_id,
        target,
        target_height: opts.height,
        fps: opts.fps,
        audio_enabled,
        audio_muted,
        sharer: Some(sharer),
        audio,
        control,
        session,
    });

    Ok(serde_json::json!({
        "sessionId": session_id,
        "encoder": encoder,
        "width": width,
        "height": height,
        "audio": audio_enabled,
        "audioIsolated": audio_enabled,
        "audioError": audio_error,
    }))
}

/// Stops native screen sharing and closes all viewer connections.
#[tauri::command]
pub async fn native_share_stop<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let inner = app.state::<NativeShare>().inner.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let old = inner.lock().ok().and_then(|mut g| g.take());
        drop(old);
    })
    .await
    .map_err(|err| format!("não deu para parar a captura nativa: {err}"))
}

/// Updates quality live during native screen sharing. Bitrate changes apply
/// immediately; resolution or FPS changes swap the GPU capture/encoder while
/// keeping all viewers connected on the same WebRTC session.
#[tauri::command]
pub async fn native_share_update_quality<R: Runtime>(
    app: AppHandle<R>,
    options: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let opts = parse_options(&options);
    #[cfg(windows)]
    {
        let inner = app.state::<NativeShare>().inner.clone();
        tauri::async_runtime::spawn_blocking(move || update_quality_windows(inner, opts))
            .await
            .map_err(|err| format!("não deu para atualizar a qualidade: {err}"))?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, opts);
        Ok(serde_json::json!({}))
    }
}

#[cfg(windows)]
fn update_quality_windows(
    inner: Arc<Mutex<Option<ActiveShare>>>,
    opts: ShareOptions,
) -> Result<serde_json::Value, String> {
    let restart = {
        let mut guard = inner
            .lock()
            .map_err(|_| "estado de captura indisponível".to_owned())?;
        let Some(active) = guard.as_mut() else {
            return Ok(serde_json::json!({}));
        };
        active
            .session
            .set_bitrate_bounds(opts.min_bitrate, opts.max_bitrate);
        let next_target = match opts.source_id.as_deref() {
            Some(id) => CaptureTarget::parse(Some(id)),
            None => active.target,
        };
        if active.target == next_target
            && active.target_height == opts.height
            && active.fps == opts.fps
        {
            if let Some(sharer) = active.sharer.as_ref() {
                sharer.set_bitrate(opts.bitrate);
                let (width, height) = sharer.dimensions();
                return Ok(serde_json::json!({ "width": width, "height": height }));
            }
            return Ok(serde_json::json!({}));
        }
        // Detach old sharer (and audio capturer if target changed) outside the lock.
        if let Ok(mut ctrl) = active.control.lock() {
            *ctrl = None;
        }
        let target_changed = active.target != next_target;
        let old_audio = if target_changed && active.audio_enabled {
            active.audio.take()
        } else {
            None
        };
        (
            active.session_id,
            next_target,
            target_changed && active.audio_enabled,
            active.audio_muted.clone(),
            active.sharer.take(),
            old_audio,
            active.session.frame_pusher(),
            active.session.audio_pusher(),
        )
    };

    let (
        session_id,
        next_target,
        switch_audio,
        audio_muted,
        old_sharer,
        old_audio,
        pusher,
        audio_pusher,
    ) = restart;
    drop(old_sharer);
    drop(old_audio);

    let new_sharer = Sharer::start(
        Config {
            width: 0,
            height: opts.height,
            fps: opts.fps,
            bitrate: opts.bitrate,
            target: next_target,
        },
        move |unit| {
            pusher.push(unit.into_frame(Instant::now()));
        },
    )?;

    let new_audio = if switch_audio {
        AudioCapturer::start(audio_target_for(next_target), audio_muted, move |pkt| {
            audio_pusher.push(pkt);
        })
        .ok()
    } else {
        None
    };

    let (width, height) = new_sharer.dimensions();
    let encoder = new_sharer.encoder_name().to_owned();
    let mut guard = inner
        .lock()
        .map_err(|_| "estado de captura indisponível".to_owned())?;
    if let Some(active) = guard.as_mut().filter(|a| a.session_id == session_id) {
        if let Ok(mut ctrl) = active.control.lock() {
            *ctrl = Some(new_sharer.control());
        }
        new_sharer.request_keyframe();
        active.target = next_target;
        active.target_height = opts.height;
        active.fps = opts.fps;
        active.sharer = Some(new_sharer);
        if switch_audio {
            active.audio = new_audio;
        }
        let audio_ok = active.audio.is_some();
        Ok(serde_json::json!({
            "encoder": encoder,
            "width": width,
            "height": height,
            "audio": audio_ok,
        }))
    } else {
        // Share was stopped while restarting capture: drop outside the lock.
        drop(guard);
        drop(new_sharer);
        drop(new_audio);
        Ok(serde_json::json!({}))
    }
}

/// Mutes or unmutes native screen-share audio live without dropping viewers.
#[tauri::command]
pub fn native_share_set_audio_muted(state: State<'_, NativeShare>, muted: bool) {
    #[cfg(windows)]
    if let Ok(guard) = state.inner.lock() {
        if let Some(active) = guard.as_ref() {
            active.audio_muted.store(muted, Ordering::Relaxed);
        }
    }
    #[cfg(not(windows))]
    let _ = (state, muted);
}

/// Adds a viewer who clicked "Assistir"; emits an `offer` via `nativeShareEvent`.
#[tauri::command]
pub fn native_share_add_viewer(state: State<'_, NativeShare>, peer: u64) -> Result<(), String> {
    #[cfg(windows)]
    {
        let guard = state
            .inner
            .lock()
            .map_err(|_| "estado de captura indisponível".to_owned())?;
        let Some(active) = guard.as_ref() else {
            return Err("captura nativa não está ativa".to_owned());
        };
        active.session.add_viewer(peer);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (state, peer);
        Err("captura nativa não está ativa".to_owned())
    }
}

/// Removes a viewer who stopped watching or left the room.
#[tauri::command]
pub fn native_share_remove_viewer(state: State<'_, NativeShare>, peer: u64) {
    #[cfg(windows)]
    if let Ok(guard) = state.inner.lock() {
        if let Some(active) = guard.as_ref() {
            active.session.remove_viewer(peer);
        }
    }
    #[cfg(not(windows))]
    let _ = (state, peer);
}

/// Delivers a viewer's SDP answer for the native H.264 offer.
#[tauri::command]
pub fn native_share_answer(state: State<'_, NativeShare>, peer: u64, sdp: String) {
    #[cfg(windows)]
    if let Ok(guard) = state.inner.lock() {
        if let Some(active) = guard.as_ref() {
            active.session.accept_answer(peer, sdp);
        }
    }
    #[cfg(not(windows))]
    let _ = (state, peer, sdp);
}

/// Delivers a trickled remote ICE candidate from a viewer.
#[tauri::command]
pub fn native_share_candidate(state: State<'_, NativeShare>, peer: u64, candidate: String) {
    #[cfg(windows)]
    if let Ok(guard) = state.inner.lock() {
        if let Some(active) = guard.as_ref() {
            active.session.add_remote_candidate(peer, candidate);
        }
    }
    #[cfg(not(windows))]
    let _ = (state, peer, candidate);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_clamps_share_options() {
        let parsed = parse_options(&serde_json::json!({
            "sourceId": "window:98765",
            "height": 721,
            "fps": 200,
            "bitrate": 99_000_000,
            "minBitrate": 50_000,
            "maxBitrate": 3_000_000,
            "stunServers": ["stun:stun.l.google.com:19302"],
        }));
        assert_eq!(parsed.source_id.as_deref(), Some("window:98765"));
        assert!(parsed.audio);
        assert_eq!(parsed.height, 720);
        assert_eq!(parsed.fps, 120);
        assert_eq!(parsed.min_bitrate, 100_000);
        assert_eq!(parsed.max_bitrate, 3_000_000);
        assert_eq!(parsed.bitrate, 3_000_000);
        assert_eq!(parsed.stun_servers, vec!["stun:stun.l.google.com:19302"]);

        let muted = parse_options(&serde_json::json!({ "audio": false }));
        assert!(!muted.audio);
    }

    #[test]
    fn serializes_signaling_events_and_skips_encoder_controls() {
        let offer = event_to_json(
            3,
            SignalEvent::Offer {
                peer_id: 9,
                sdp: "v=0\r\n".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(offer["sessionId"], 3);
        assert_eq!(offer["kind"], "offer");
        assert_eq!(offer["peerId"], 9);
        assert_eq!(offer["sdp"], "v=0\r\n");

        let cand = event_to_json(
            3,
            SignalEvent::LocalCandidate {
                peer_id: 9,
                candidate: "candidate:1 1 UDP 1 1.2.3.4 5000 typ srflx".to_owned(),
                sdp_mid: "0".to_owned(),
                sdp_mline_index: 0,
            },
        )
        .unwrap();
        assert_eq!(cand["kind"], "candidate");
        assert_eq!(cand["candidate"]["sdpMid"], "0");

        assert!(event_to_json(3, SignalEvent::RequestKeyframe).is_none());
        assert!(event_to_json(3, SignalEvent::TargetBitrate(1_500_000)).is_none());
    }
}
