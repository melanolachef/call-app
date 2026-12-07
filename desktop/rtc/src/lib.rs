//! Native screen sharing, step 2 of phase 1 (`docs/nativo/02-webrtc.md`):
//! WebRTC transport built on `str0m` (pure Rust, sans-IO).
//!
//! One GPU encoder produces H.264 Annex B access units; `Str0mSender` fans
//! them out to every connected viewer over separate `sendonly` WebRTC
//! connections, signaled inside `{ native: ... }` on the existing room
//! WebSocket. Viewers' bandwidth estimates are combined into a single bitrate
//! target, and PLI/FIR keyframe requests are coalesced to at most 1 per 500 ms.

mod bitrate;
pub mod mesh;
pub mod native_recv;
mod session;
pub mod stun;
pub mod turn;
mod viewer;

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::crypto::{self, CryptoProvider};

use crate::bitrate::{BitrateController, KeyframeCoalescer};
use crate::turn::ResolvedTurn;
use crate::viewer::{Viewer, ViewerParams};

pub use crate::bitrate::KEYFRAME_MIN_GAP;
pub use crate::mesh::{MeshConfig, MeshEvent, MeshRtc, TrackKind, VideoCodec};
pub use crate::native_recv::{NativeReceiver, NativeRecvEvent};
pub use crate::session::{AudioPusher, FramePusher, ShareSession};
pub use crate::turn::TurnServer;

/// Configuration for a native screen sharing session.
#[derive(Clone, Debug)]
pub struct ShareConfig {
    /// Starting bitrate in bits per second (e.g. 2_500_000 for 720p30).
    pub initial_bitrate: u32,
    /// Minimum bitrate floor in bits per second.
    pub min_bitrate: u32,
    /// Maximum bitrate ceiling from the quality box, in bits per second.
    pub max_bitrate: u32,
    /// Include an Opus stereo 48 kHz sendonly audio track alongside video.
    pub enable_audio: bool,
    /// STUN server URLs from the room's ICE config (e.g. `stun:stun.l.google.com:19302`).
    pub stun_servers: Vec<String>,
    /// Optional UDP TURN servers from the room's ICE config.
    pub turn_servers: Vec<TurnServer>,
    /// Override host IPv4 (useful in tests); `None` auto-discovers the primary LAN IP.
    pub host_ip: Option<Ipv4Addr>,
}

impl Default for ShareConfig {
    fn default() -> Self {
        Self {
            initial_bitrate: 2_500_000,
            min_bitrate: 400_000,
            max_bitrate: 4_000_000,
            enable_audio: false,
            stun_servers: vec!["stun:stun.l.google.com:19302".to_owned()],
            turn_servers: Vec::new(),
            host_ip: None,
        }
    }
}

/// One encoded H.264 Annex B access unit (filler NAL 12 already stripped).
#[derive(Clone, Debug)]
pub struct Frame {
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    pub captured: Instant,
    /// Capture timestamp in 90 kHz RTP clock units since sharing started.
    pub rtp_time_90khz: u64,
}

/// One encoded Opus audio frame (48 kHz, typically 20 ms = 960 RTP ticks).
#[derive(Clone, Debug)]
pub struct AudioPacket {
    pub data: Arc<[u8]>,
    pub captured: Instant,
    /// Capture timestamp in 48 kHz RTP clock units since sharing started.
    pub rtp_time_48khz: u64,
}

/// Outbound signaling messages and encoder control events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignalEvent {
    /// Send `{ native: { description: { type: "offer", sdp } } }` to `peer_id`.
    Offer { peer_id: u64, sdp: String },
    /// Send `{ native: { candidate: { candidate, sdpMid, sdpMLineIndex } } }` to `peer_id`.
    LocalCandidate {
        peer_id: u64,
        candidate: String,
        sdp_mid: String,
        sdp_mline_index: u16,
    },
    /// ICE + DTLS connected for this viewer; video is flowing.
    Connected { peer_id: u64 },
    /// Viewer disconnected.
    Disconnected { peer_id: u64 },
    /// Viewer's browser rejected H.264 (e.g. Firefox without OpenH264): fall back
    /// to WebView sharing for this peer.
    Unsupported { peer_id: u64 },
    /// Ask the GPU encoder for a fresh IDR keyframe (coalesced across viewers).
    RequestKeyframe,
    /// New target bitrate (bits/s) for the GPU encoder.
    TargetBitrate(u32),
}

/// Stack-agnostic interface for native screen sharing (`docs/nativo/02-webrtc.md`).
/// Hiding `str0m` behind this trait lets us swap implementations without
/// touching the capture loop or the page bridge.
pub trait ScreenSender {
    fn add_viewer(&mut self, peer_id: u64, now: Instant) -> std::io::Result<()>;
    fn remove_viewer(&mut self, peer_id: u64);
    fn viewer_count(&self) -> usize;
    fn accept_answer(&mut self, peer_id: u64, sdp: &str) -> Result<(), String>;
    fn add_remote_candidate(&mut self, peer_id: u64, candidate: &str);
    fn push_frame(&mut self, frame: &Frame);
    fn push_audio(&mut self, packet: &AudioPacket);
    fn set_bitrate_bounds(&mut self, min_bitrate: u32, max_bitrate: u32);
    fn poll(&mut self, now: Instant) -> (Vec<SignalEvent>, Instant);
}

/// Multi-viewer `str0m` implementation of [`ScreenSender`].
pub struct Str0mSender {
    crypto: Arc<CryptoProvider>,
    host_ip: Ipv4Addr,
    stun_addrs: Vec<SocketAddr>,
    turn_servers: Vec<ResolvedTurn>,
    enable_audio: bool,
    initial_bitrate: u32,
    min_bitrate: u32,
    max_bitrate: u32,
    viewers: BTreeMap<u64, Viewer>,
    bitrate: BitrateController,
    keyframes: KeyframeCoalescer,
    pending_events: Vec<SignalEvent>,
    recv_buf: Vec<u8>,
}

impl Str0mSender {
    pub fn new(config: ShareConfig) -> Self {
        let crypto = Arc::new(crypto::from_feature_flags());
        let host_ip = config.host_ip.unwrap_or_else(stun::discover_host_ipv4);
        let stun_addrs = config
            .stun_servers
            .iter()
            .filter_map(|u| stun::resolve_stun_server(u))
            .collect();
        let turn_servers = config
            .turn_servers
            .iter()
            .filter_map(turn::resolve_turn_server)
            .collect();
        let bitrate = BitrateController::new(
            config.initial_bitrate,
            config.min_bitrate,
            config.max_bitrate,
        );
        Self {
            crypto,
            host_ip,
            stun_addrs,
            turn_servers,
            enable_audio: config.enable_audio,
            initial_bitrate: config.initial_bitrate,
            min_bitrate: config.min_bitrate,
            max_bitrate: config.max_bitrate,
            viewers: BTreeMap::new(),
            bitrate,
            keyframes: KeyframeCoalescer::default(),
            pending_events: Vec::new(),
            recv_buf: vec![0u8; 2048],
        }
    }

    pub fn viewer_count(&self) -> usize {
        self.viewers.len()
    }

    pub fn connected_count(&self) -> usize {
        self.viewers.values().filter(|v| v.connected).count()
    }

    pub fn target_bitrate(&self) -> u32 {
        self.bitrate.current()
    }

    pub fn host_ip(&self) -> Ipv4Addr {
        self.host_ip
    }
}

impl ScreenSender for Str0mSender {
    fn add_viewer(&mut self, peer_id: u64, now: Instant) -> std::io::Result<()> {
        let (viewer, sdp) = Viewer::new(
            peer_id,
            ViewerParams {
                crypto: self.crypto.clone(),
                host_ip: self.host_ip,
                initial_bitrate: self.initial_bitrate,
                min_bitrate: self.min_bitrate,
                max_bitrate: self.max_bitrate,
                enable_audio: self.enable_audio,
                stun_addrs: &self.stun_addrs,
                turn_servers: &self.turn_servers,
            },
            now,
        )?;
        self.viewers.insert(peer_id, viewer);
        self.pending_events
            .push(SignalEvent::Offer { peer_id, sdp });
        Ok(())
    }

    fn remove_viewer(&mut self, peer_id: u64) {
        self.viewers.remove(&peer_id);
        if self.viewers.is_empty() {
            if let Some(target) = self.bitrate.reset(self.initial_bitrate) {
                self.pending_events.push(SignalEvent::TargetBitrate(target));
            }
        }
    }

    fn viewer_count(&self) -> usize {
        self.viewers.len()
    }

    fn accept_answer(&mut self, peer_id: u64, sdp: &str) -> Result<(), String> {
        let Some(viewer) = self.viewers.get_mut(&peer_id) else {
            return Err(format!("unknown viewer {peer_id}"));
        };
        let mut local = Vec::new();
        let accepted_h264 = viewer.accept_answer(sdp, &mut local)?;
        let mut need_kf = false;
        viewer.to_signal_events(local, &mut self.pending_events, &mut need_kf);
        if need_kf {
            self.keyframes.request();
        }
        if !accepted_h264 {
            self.viewers.remove(&peer_id);
            self.pending_events
                .push(SignalEvent::Unsupported { peer_id });
        }
        Ok(())
    }

    fn add_remote_candidate(&mut self, peer_id: u64, candidate: &str) {
        let Some(viewer) = self.viewers.get_mut(&peer_id) else {
            return;
        };
        let mut local = Vec::new();
        viewer.add_remote_candidate(candidate, &mut local);
        let mut need_kf = false;
        viewer.to_signal_events(local, &mut self.pending_events, &mut need_kf);
        if need_kf {
            self.keyframes.request();
        }
    }

    fn push_frame(&mut self, frame: &Frame) {
        let mut need_kf = false;
        for viewer in self.viewers.values_mut() {
            let mut local = Vec::new();
            viewer.push_frame(frame, &mut local);
            viewer.to_signal_events(local, &mut self.pending_events, &mut need_kf);
        }
        if need_kf {
            self.keyframes.request();
        }
    }

    fn push_audio(&mut self, packet: &AudioPacket) {
        let mut need_kf = false;
        for viewer in self.viewers.values_mut() {
            let mut local = Vec::new();
            viewer.push_audio(packet, &mut local);
            viewer.to_signal_events(local, &mut self.pending_events, &mut need_kf);
        }
        if need_kf {
            self.keyframes.request();
        }
    }

    fn set_bitrate_bounds(&mut self, min_bitrate: u32, max_bitrate: u32) {
        self.min_bitrate = min_bitrate;
        self.max_bitrate = max_bitrate;
        if let Some(target) = self.bitrate.set_bounds(min_bitrate, max_bitrate) {
            self.pending_events.push(SignalEvent::TargetBitrate(target));
        }
        let mut need_kf = false;
        for viewer in self.viewers.values_mut() {
            let mut local = Vec::new();
            viewer.set_bwe_bounds(min_bitrate, max_bitrate, &mut local);
            viewer.to_signal_events(local, &mut self.pending_events, &mut need_kf);
        }
        if need_kf {
            self.keyframes.request();
        }
    }

    fn poll(&mut self, now: Instant) -> (Vec<SignalEvent>, Instant) {
        let mut events = std::mem::take(&mut self.pending_events);
        let mut need_kf = false;
        let mut next_wake = now + Duration::from_millis(50);

        for viewer in self.viewers.values_mut() {
            let mut local = Vec::new();
            viewer.poll(now, &mut self.recv_buf, &mut local);
            viewer.to_signal_events(local, &mut events, &mut need_kf);
            if viewer.next_timeout < next_wake {
                next_wake = viewer.next_timeout;
            }
        }

        if need_kf {
            self.keyframes.request();
        }
        if self.keyframes.take_due(now) {
            events.push(SignalEvent::RequestKeyframe);
        }
        if let Some(kf_due) = self.keyframes.next_due() {
            if kf_due < next_wake {
                next_wake = kf_due;
            }
        }

        let estimates = self
            .viewers
            .values()
            .filter_map(|v| v.mature_estimate_bps(now));
        if let Some(target) = self.bitrate.update(estimates, now) {
            events.push(SignalEvent::TargetBitrate(target));
        }

        (events, next_wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, UdpSocket};
    use str0m::change::SdpOffer;
    use str0m::media::MediaKind;
    use str0m::net::Receive;
    use str0m::{Candidate, Event, Input, Output, Rtc};

    /// Pure-Rust end-to-end str0m <-> str0m handshake and H.264 frame delivery
    /// over real loopback UDP sockets, plus Firefox-no-H264 rejection test.
    #[test]
    fn delivers_h264_frame_over_real_udp_between_sender_and_receiver() {
        let now = Instant::now();
        let mut sender = Str0mSender::new(ShareConfig {
            stun_servers: Vec::new(),
            host_ip: Some(Ipv4Addr::LOCALHOST),
            ..ShareConfig::default()
        });
        sender.add_viewer(7, now).expect("add viewer");
        let (events, _) = sender.poll(now);
        let offer_sdp = events
            .iter()
            .find_map(|e| match e {
                SignalEvent::Offer { peer_id: 7, sdp } => Some(sdp.clone()),
                _ => None,
            })
            .expect("offer emitted");
        assert!(offer_sdp.contains("H264/90000"));
        assert!(offer_sdp.contains("a=sendonly"));
        assert!(offer_sdp.contains("packetization-mode=1"));

        // Receiver str0m peer (simulating a browser answering the offer).
        let crypto = Arc::new(crypto::from_feature_flags());
        let recv_sock =
            UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        recv_sock.set_nonblocking(true).unwrap();
        let recv_addr = recv_sock.local_addr().unwrap();
        let mut recv_rtc = Rtc::builder().set_crypto_provider(crypto).build(now);
        recv_rtc
            .add_local_candidate(Candidate::host(recv_addr, str0m::net::Protocol::Udp).unwrap());
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());

        let offer = SdpOffer::from_sdp_string(&offer_sdp).expect("parse offer");
        let answer = recv_rtc
            .sdp_api()
            .accept_offer(offer)
            .expect("accept offer");
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());

        sender
            .accept_answer(7, &answer.to_sdp_string())
            .expect("accept answer");

        // Drive both sides until connected.
        let mut sender_connected = false;
        let mut recv_connected = false;
        let mut received_media = Vec::new();
        let mut buf = [0u8; 2048];
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut frame_sent = false;

        // Minimal Annex B SPS + PPS + IDR slice.
        let fake_idr: Arc<[u8]> = Arc::from(
            [
                0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x1F, 0xDA, 0x05, 0x07, 0xE4, // SPS
                0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, // PPS
                0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x11, 0x22, 0x33, 0x44, // IDR
            ]
            .as_slice(),
        );

        while Instant::now() < deadline && received_media.is_empty() {
            let t = Instant::now();
            let (evs, _) = sender.poll(t);
            for ev in evs {
                if matches!(ev, SignalEvent::Connected { peer_id: 7 }) {
                    sender_connected = true;
                }
            }

            while let Ok((n, src)) = recv_sock.recv_from(&mut buf) {
                if let Ok(r) = Receive::new(str0m::net::Protocol::Udp, src, recv_addr, &buf[..n]) {
                    let _ = recv_rtc.handle_input(Input::Receive(t, r));
                    drain_recv(
                        &mut recv_rtc,
                        &recv_sock,
                        &mut recv_connected,
                        &mut received_media,
                    );
                }
            }
            let _ = recv_rtc.handle_input(Input::Timeout(t));
            drain_recv(
                &mut recv_rtc,
                &recv_sock,
                &mut recv_connected,
                &mut received_media,
            );

            if sender_connected && recv_connected && !frame_sent {
                // First send a P-frame (should be skipped until first keyframe).
                sender.push_frame(&Frame {
                    data: Arc::from([0, 0, 0, 1, 0x41, 0x9A, 0x02].as_slice()),
                    keyframe: false,
                    captured: t,
                    rtp_time_90khz: 0,
                });
                // Then send the IDR keyframe.
                sender.push_frame(&Frame {
                    data: fake_idr.clone(),
                    keyframe: true,
                    captured: t,
                    rtp_time_90khz: 3000,
                });
                frame_sent = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(sender_connected, "sender should reach Connected");
        assert!(recv_connected, "receiver should reach Connected");
        assert!(
            !received_media.is_empty(),
            "receiver should receive H.264 media data"
        );
        assert_eq!(received_media[0].0, MediaKind::Video);
        assert!(
            received_media[0].1.contains(&0x65),
            "IDR NAL must arrive intact"
        );
    }

    #[test]
    fn emits_unsupported_when_remote_refuses_h264() {
        let now = Instant::now();
        let mut sender = Str0mSender::new(ShareConfig {
            stun_servers: Vec::new(),
            host_ip: Some(Ipv4Addr::LOCALHOST),
            ..ShareConfig::default()
        });
        sender.add_viewer(9, now).unwrap();
        let (evs, _) = sender.poll(now);
        let offer_sdp = evs
            .into_iter()
            .find_map(|e| match e {
                SignalEvent::Offer { sdp, .. } => Some(sdp),
                _ => None,
            })
            .unwrap();

        // Simulate a Firefox peer that only supports VP8 (no H.264 plugin).
        let crypto = Arc::new(crypto::from_feature_flags());
        let mut firefox = Rtc::builder()
            .set_crypto_provider(crypto)
            .clear_codecs()
            .enable_vp8(true)
            .build(now);
        let offer = SdpOffer::from_sdp_string(&offer_sdp).unwrap();
        let answer = firefox.sdp_api().accept_offer(offer).unwrap();

        sender.accept_answer(9, &answer.to_sdp_string()).unwrap();
        let (evs, _) = sender.poll(now);
        assert!(
            evs.contains(&SignalEvent::Unsupported { peer_id: 9 }),
            "expected Unsupported when peer has no H.264, got {evs:?}"
        );
        assert_eq!(sender.viewer_count(), 0);
    }

    #[test]
    fn delivers_h264_video_and_opus_audio_together() {
        let now = Instant::now();
        let mut sender = Str0mSender::new(ShareConfig {
            enable_audio: true,
            stun_servers: Vec::new(),
            host_ip: Some(Ipv4Addr::LOCALHOST),
            ..ShareConfig::default()
        });
        sender.add_viewer(11, now).expect("add viewer");
        let (events, _) = sender.poll(now);
        let offer_sdp = events
            .iter()
            .find_map(|e| match e {
                SignalEvent::Offer { peer_id: 11, sdp } => Some(sdp.clone()),
                _ => None,
            })
            .expect("offer emitted");
        assert!(offer_sdp.contains("m=video"));
        assert!(offer_sdp.contains("m=audio"));
        assert!(offer_sdp.contains("opus/48000/2"));

        let crypto = Arc::new(crypto::from_feature_flags());
        let recv_sock =
            UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        recv_sock.set_nonblocking(true).unwrap();
        let recv_addr = recv_sock.local_addr().unwrap();
        let mut recv_rtc = Rtc::builder().set_crypto_provider(crypto).build(now);
        recv_rtc
            .add_local_candidate(Candidate::host(recv_addr, str0m::net::Protocol::Udp).unwrap());
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());

        let offer = SdpOffer::from_sdp_string(&offer_sdp).unwrap();
        let answer = recv_rtc.sdp_api().accept_offer(offer).unwrap();
        drain_recv(&mut recv_rtc, &recv_sock, &mut false, &mut Vec::new());
        sender.accept_answer(11, &answer.to_sdp_string()).unwrap();

        let mut sender_connected = false;
        let mut recv_connected = false;
        let mut received = Vec::new();
        let mut buf = [0u8; 2048];
        let mut pushed = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        let fake_idr: Arc<[u8]> = Arc::from(
            [
                0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x1F, 0xDA, 0x05, 0x07, 0xE4, 0, 0, 0, 1, 0x68, 0xCE,
                0x3C, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x11, 0x22,
            ]
            .as_slice(),
        );
        // Valid 3-byte Opus silence TOC frame.
        let opus_silence: Arc<[u8]> = Arc::from([0xF8u8, 0xFF, 0xFE].as_slice());

        while Instant::now() < deadline && received.len() < 2 {
            let t = Instant::now();
            let (evs, _) = sender.poll(t);
            for ev in evs {
                if matches!(ev, SignalEvent::Connected { peer_id: 11 }) {
                    sender_connected = true;
                }
            }
            while let Ok((n, src)) = recv_sock.recv_from(&mut buf) {
                if let Ok(r) = Receive::new(str0m::net::Protocol::Udp, src, recv_addr, &buf[..n]) {
                    let _ = recv_rtc.handle_input(Input::Receive(t, r));
                    drain_recv(
                        &mut recv_rtc,
                        &recv_sock,
                        &mut recv_connected,
                        &mut received,
                    );
                }
            }
            let _ = recv_rtc.handle_input(Input::Timeout(t));
            drain_recv(
                &mut recv_rtc,
                &recv_sock,
                &mut recv_connected,
                &mut received,
            );

            if sender_connected && recv_connected && !pushed {
                sender.push_frame(&Frame {
                    data: fake_idr.clone(),
                    keyframe: true,
                    captured: t,
                    rtp_time_90khz: 3000,
                });
                sender.push_audio(&AudioPacket {
                    data: opus_silence.clone(),
                    captured: t,
                    rtp_time_48khz: 960,
                });
                pushed = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(received.len() >= 2, "expected both video and audio packets");
    }

    fn drain_recv(
        rtc: &mut Rtc,
        sock: &UdpSocket,
        connected: &mut bool,
        media: &mut Vec<(MediaKind, Vec<u8>)>,
    ) {
        loop {
            match rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    let _ = sock.send_to(&t.contents, t.destination);
                }
                Ok(Output::Timeout(_)) => return,
                Ok(Output::Event(Event::Connected)) => *connected = true,
                Ok(Output::Event(Event::MediaData(d))) => {
                    media.push((MediaKind::Video, d.data.to_vec()));
                }
                Ok(Output::Event(_)) => {}
                Err(_) => return,
            }
        }
    }
}
