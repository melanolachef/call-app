//! Full bidirectional 4-transceiver WebRTC mesh peer (`str0m`) compatible
//! with the browser room protocol (`static/room/webrtc.js` &
//! `docs/nativo/01-protocolo.md`):
//!
//! 1. `video` (`sendrecv`) — shared screen
//! 2. `audio` (`sendrecv`) — shared screen audio
//! 3. `audio` (`sendrecv`) — voice channel (Opus 48 kHz)
//! 4. `video` (`sendrecv`) — camera
//!
//! Whoever joins later (`initiator = true`) creates the SDP offer with those
//! 4 m-lines in order; whoever was already in the room accepts the offer and
//! answers. Both sides can then send and receive media without renegotiating.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::crypto::{self, CryptoProvider};
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcError};

use crate::stun::{self, TransactionId};
use crate::turn::{self, ResolvedTurn, TurnClient, TurnEvent, TurnServer};
use crate::{AudioPacket, Frame};

/// Configuration for a full bidirectional WebRTC mesh participant.
#[derive(Clone, Debug)]
pub struct MeshConfig {
    pub stun_servers: Vec<String>,
    pub turn_servers: Vec<TurnServer>,
    pub host_ip: Option<Ipv4Addr>,
}

impl Default for MeshConfig {
    fn default() -> Self {
        Self {
            stun_servers: vec!["stun:stun.l.google.com:19302".to_owned()],
            turn_servers: Vec::new(),
            host_ip: None,
        }
    }
}

/// Which of the 4 fixed CPX Call media tracks an incoming packet belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    ScreenVideo,
    ScreenAudio,
    Voice,
    Camera,
}

/// Video codec of an incoming frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Vp8,
    Other,
}

/// Events emitted by [`MeshRtc::poll`].
#[derive(Clone, Debug)]
pub enum MeshEvent {
    Offer {
        peer_id: u64,
        sdp: String,
    },
    Answer {
        peer_id: u64,
        sdp: String,
    },
    LocalCandidate {
        peer_id: u64,
        candidate: String,
        sdp_mid: String,
        sdp_mline_index: u16,
    },
    Connected {
        peer_id: u64,
    },
    Disconnected {
        peer_id: u64,
    },
    /// Encoded Opus packet received on Voice or ScreenAudio track.
    AudioData {
        peer_id: u64,
        track: TrackKind,
        opus: Arc<[u8]>,
        rtp_time_48khz: u64,
    },
    /// Encoded video access unit received on ScreenVideo or Camera track.
    VideoData {
        peer_id: u64,
        track: TrackKind,
        codec: VideoCodec,
        data: Arc<[u8]>,
        rtp_time_90khz: u64,
    },
    KeyframeRequested {
        peer_id: u64,
        track: TrackKind,
    },
}

struct MeshPeer {
    peer_id: u64,
    rtc: Rtc,
    socket: UdpSocket,
    local_addr: SocketAddr,
    pending_offer: Option<SdpPendingOffer>,
    screen_video_mid: Option<Mid>,
    screen_audio_mid: Option<Mid>,
    voice_mid: Option<Mid>,
    camera_mid: Option<Mid>,
    connected: bool,
    next_timeout: Instant,
    stun_tx: Option<TransactionId>,
    srflx_found: bool,
    turn: Option<TurnClient>,
}

impl MeshPeer {
    fn new(
        peer_id: u64,
        initiator: bool,
        crypto: Arc<CryptoProvider>,
        host_ip: Ipv4Addr,
        stun_addrs: &[SocketAddr],
        turn_servers: &[ResolvedTurn],
        now: Instant,
    ) -> std::io::Result<(Self, Option<String>)> {
        let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(host_ip), 0))?;
        socket.set_nonblocking(true)?;
        let local_addr = socket.local_addr()?;

        // Advertise Opus + all standard H.264 profiles (no VP8) so browsers
        // always negotiate H.264, which cpx-app decodes natively (D3D11VA / OpenH264).
        let config = Rtc::builder()
            .set_crypto_provider(crypto)
            .clear_codecs()
            .enable_opus(true, false)
            .enable_h264(true);
        let mut rtc = config.build(now);

        let host_cand = Candidate::host(local_addr, Protocol::Udp)
            .map_err(|e| std::io::Error::other(format!("host candidate: {e}")))?;
        rtc.add_local_candidate(host_cand);

        let turn = if !host_ip.is_loopback() {
            turn_servers
                .first()
                .cloned()
                .map(|r| TurnClient::new(peer_id, r, now))
        } else {
            None
        };

        let mut peer = Self {
            peer_id,
            rtc,
            socket,
            local_addr,
            pending_offer: None,
            screen_video_mid: None,
            screen_audio_mid: None,
            voice_mid: None,
            camera_mid: None,
            connected: false,
            next_timeout: now,
            stun_tx: None,
            srflx_found: false,
            turn,
        };
        let mut ignored = Vec::new();
        peer.drain(&mut ignored);

        let offer_sdp = if initiator {
            // Exact CPX Call m-line order: screen video, screen audio, voice, camera.
            let mut api = peer.rtc.sdp_api();
            let sv = api.add_media(MediaKind::Video, Direction::SendRecv, None, None, None);
            let sa = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
            let vo = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
            let cam = api.add_media(MediaKind::Video, Direction::SendRecv, None, None, None);
            let (offer, pending) = api.apply().expect("4 sendrecv m-lines produce offer");
            peer.screen_video_mid = Some(sv);
            peer.screen_audio_mid = Some(sa);
            peer.voice_mid = Some(vo);
            peer.camera_mid = Some(cam);
            peer.pending_offer = Some(pending);
            peer.drain(&mut ignored);
            Some(offer.to_sdp_string())
        } else {
            None
        };

        if !stun_addrs.is_empty() && !host_ip.is_loopback() {
            let tx = stun::new_transaction_id(peer_id);
            let req = stun::binding_request(tx);
            for &s in stun_addrs {
                let _ = peer.socket.send_to(&req, s);
            }
            peer.stun_tx = Some(tx);
        }
        peer.flush_turn(now);
        Ok((peer, offer_sdp))
    }

    fn accept_offer(&mut self, sdp: &str, out: &mut Vec<MeshEvent>) -> Result<String, String> {
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|e| format!("invalid offer: {e}"))?;
        let answer = self
            .rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| format!("accept_offer: {e}"))?;
        self.drain(out);
        Ok(answer.to_sdp_string())
    }

    fn accept_answer(&mut self, sdp: &str, out: &mut Vec<MeshEvent>) -> Result<(), String> {
        let pending = self
            .pending_offer
            .take()
            .ok_or_else(|| "no pending offer".to_owned())?;
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(|e| format!("invalid answer: {e}"))?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| format!("accept_answer: {e}"))?;
        self.drain(out);
        Ok(())
    }

    fn track_for_mid(&self, mid: Mid) -> Option<TrackKind> {
        if self.screen_video_mid == Some(mid) {
            Some(TrackKind::ScreenVideo)
        } else if self.screen_audio_mid == Some(mid) {
            Some(TrackKind::ScreenAudio)
        } else if self.voice_mid == Some(mid) {
            Some(TrackKind::Voice)
        } else if self.camera_mid == Some(mid) {
            Some(TrackKind::Camera)
        } else {
            None
        }
    }

    fn add_remote_candidate(&mut self, line: &str, out: &mut Vec<MeshEvent>) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(cand) = Candidate::from_sdp_string(trimmed) {
            self.rtc.add_remote_candidate(cand);
            self.drain(out);
        }
    }

    fn write_opus(
        &mut self,
        mid: Option<Mid>,
        pkt: &AudioPacket,
        out: &mut Vec<MeshEvent>,
    ) -> bool {
        let (true, Some(mid)) = (self.connected, mid) else {
            return false;
        };
        let Some(writer) = self.rtc.writer(mid) else {
            return false;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::Opus)
            .map(|p| p.pt())
        else {
            return false;
        };
        let ok = writer
            .write(
                pt,
                pkt.captured,
                MediaTime::new(pkt.rtp_time_48khz, Frequency::FORTY_EIGHT_KHZ),
                pkt.data.clone(),
            )
            .is_ok();
        self.drain(out);
        ok
    }

    fn request_screen_keyframe(&mut self, out: &mut Vec<MeshEvent>) -> bool {
        let (true, Some(mid)) = (self.connected, self.screen_video_mid) else {
            return false;
        };
        let Some(mut writer) = self.rtc.writer(mid) else {
            return false;
        };
        let ok = writer
            .request_keyframe(None, KeyframeRequestKind::Pli)
            .is_ok();
        self.drain(out);
        ok
    }

    fn request_camera_keyframe(&mut self, out: &mut Vec<MeshEvent>) -> bool {
        let (true, Some(mid)) = (self.connected, self.camera_mid) else {
            return false;
        };
        let Some(mut writer) = self.rtc.writer(mid) else {
            return false;
        };
        let ok = writer
            .request_keyframe(None, KeyframeRequestKind::Pli)
            .is_ok();
        self.drain(out);
        ok
    }

    fn write_h264(&mut self, mid: Option<Mid>, frame: &Frame, out: &mut Vec<MeshEvent>) -> bool {
        let (true, Some(mid)) = (self.connected, mid) else {
            return false;
        };
        let Some(writer) = self.rtc.writer(mid) else {
            return false;
        };
        let Some(pt) = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::H264)
            .map(|p| p.pt())
        else {
            return false;
        };
        let ok = writer
            .write(
                pt,
                frame.captured,
                MediaTime::from_90khz(frame.rtp_time_90khz),
                frame.data.clone(),
            )
            .is_ok();
        self.drain(out);
        ok
    }

    fn poll(&mut self, now: Instant, buf: &mut [u8], out: &mut Vec<MeshEvent>) {
        self.flush_turn(now);
        loop {
            match self.socket.recv_from(buf) {
                Ok((n, source)) => {
                    let pkt = &buf[..n];
                    if let Some(tx) = self.stun_tx {
                        if !self.srflx_found {
                            if let Some(mapped) = stun::parse_binding_response(pkt, &tx) {
                                self.srflx_found = true;
                                self.add_srflx(mapped, out);
                                continue;
                            }
                        }
                    }
                    if let Some(turn) = self.turn.as_mut() {
                        match turn.handle_packet(source, pkt, now) {
                            TurnEvent::Allocated(relayed) => {
                                self.flush_turn(now);
                                self.add_relayed(relayed, out);
                                continue;
                            }
                            TurnEvent::Data { peer, data } => {
                                if let Some(relayed) =
                                    self.turn.as_ref().and_then(|t| t.relayed_addr())
                                {
                                    if let Ok(r) = Receive::new(Protocol::Udp, peer, relayed, &data)
                                    {
                                        let _ = self.rtc.handle_input(Input::Receive(now, r));
                                        self.drain(out);
                                    }
                                }
                                continue;
                            }
                            TurnEvent::Handled => {
                                self.flush_turn(now);
                                continue;
                            }
                            TurnEvent::Ignored => {}
                        }
                    }
                    if let Ok(r) = Receive::new(Protocol::Udp, source, self.local_addr, pkt) {
                        let _ = self.rtc.handle_input(Input::Receive(now, r));
                        self.drain(out);
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => break,
            }
        }
        if now >= self.next_timeout {
            let _ = self.rtc.handle_input(Input::Timeout(now));
            self.drain(out);
        }
        self.flush_turn(now);
    }

    fn flush_turn(&mut self, now: Instant) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let server = turn.server_addr();
        for pkt in turn.poll(now) {
            let _ = self.socket.send_to(&pkt, server);
        }
    }

    fn primary_mid_str(&self) -> String {
        self.screen_video_mid
            .or(self.voice_mid)
            .map(|m| m.to_string())
            .unwrap_or_else(|| "0".to_owned())
    }

    fn add_srflx(&mut self, mapped: SocketAddr, out: &mut Vec<MeshEvent>) {
        if mapped == self.local_addr {
            return;
        }
        let Ok(cand) = Candidate::server_reflexive(mapped, self.local_addr, Protocol::Udp) else {
            return;
        };
        let line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(out);
            out.push(MeshEvent::LocalCandidate {
                peer_id: self.peer_id,
                candidate: line,
                sdp_mid: self.primary_mid_str(),
                sdp_mline_index: 0,
            });
        }
    }

    fn add_relayed(&mut self, relayed: SocketAddr, out: &mut Vec<MeshEvent>) {
        let Ok(cand) = Candidate::relayed(relayed, self.local_addr, Protocol::Udp) else {
            return;
        };
        let line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(out);
            out.push(MeshEvent::LocalCandidate {
                peer_id: self.peer_id,
                candidate: line,
                sdp_mid: self.primary_mid_str(),
                sdp_mline_index: 0,
            });
        }
    }

    fn drain(&mut self, out: &mut Vec<MeshEvent>) {
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    let relayed = self.turn.as_ref().and_then(|c| c.relayed_addr());
                    if relayed == Some(t.source) {
                        let now = Instant::now();
                        if let Some(turn) = self.turn.as_mut() {
                            let server = turn.server_addr();
                            if let Some(wrapped) = turn.wrap_send(t.destination, &t.contents, now) {
                                for ctrl in turn.poll(now) {
                                    let _ = self.socket.send_to(&ctrl, server);
                                }
                                let _ = self.socket.send_to(&wrapped, server);
                            }
                        }
                    } else {
                        let _ = self.socket.send_to(&t.contents, t.destination);
                    }
                }
                Ok(Output::Timeout(t)) => {
                    self.next_timeout = t;
                    return;
                }
                Ok(Output::Event(ev)) => self.handle_event(ev, out),
                Err(RtcError::Io(_)) => {
                    self.next_timeout = Instant::now() + Duration::from_millis(20);
                    return;
                }
                Err(_) => {
                    self.next_timeout = Instant::now() + Duration::from_millis(50);
                    return;
                }
            }
        }
    }

    fn handle_event(&mut self, ev: Event, out: &mut Vec<MeshEvent>) {
        match ev {
            Event::MediaAdded(ma) => match ma.kind {
                MediaKind::Video => {
                    if self.screen_video_mid.is_none() {
                        self.screen_video_mid = Some(ma.mid);
                    } else if self.camera_mid.is_none() {
                        self.camera_mid = Some(ma.mid);
                    }
                }
                MediaKind::Audio => {
                    if self.screen_audio_mid.is_none() {
                        self.screen_audio_mid = Some(ma.mid);
                    } else if self.voice_mid.is_none() {
                        self.voice_mid = Some(ma.mid);
                    }
                }
            },
            Event::Connected => {
                if !self.connected {
                    self.connected = true;
                    out.push(MeshEvent::Connected {
                        peer_id: self.peer_id,
                    });
                }
            }
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                if self.connected {
                    self.connected = false;
                    out.push(MeshEvent::Disconnected {
                        peer_id: self.peer_id,
                    });
                }
            }
            Event::MediaData(data) => {
                let Some(track) = self.track_for_mid(data.mid) else {
                    return;
                };
                match track {
                    TrackKind::Voice | TrackKind::ScreenAudio => {
                        out.push(MeshEvent::AudioData {
                            peer_id: self.peer_id,
                            track,
                            opus: data.data,
                            rtp_time_48khz: data.time.numer(),
                        });
                    }
                    TrackKind::ScreenVideo | TrackKind::Camera => {
                        let codec = match data.params.spec().codec {
                            Codec::H264 => VideoCodec::H264,
                            Codec::Vp8 => VideoCodec::Vp8,
                            _ => VideoCodec::Other,
                        };
                        out.push(MeshEvent::VideoData {
                            peer_id: self.peer_id,
                            track,
                            codec,
                            data: data.data,
                            rtp_time_90khz: data.time.numer(),
                        });
                    }
                }
            }
            Event::KeyframeRequest(req) => {
                if let Some(track) = self.track_for_mid(req.mid) {
                    out.push(MeshEvent::KeyframeRequested {
                        peer_id: self.peer_id,
                        track,
                    });
                }
            }
            _ => {}
        }
    }
}

/// Multi-peer bidirectional WebRTC mesh engine for the standalone native app.
pub struct MeshRtc {
    crypto: Arc<CryptoProvider>,
    host_ip: Ipv4Addr,
    stun_addrs: Vec<SocketAddr>,
    turn_servers: Vec<ResolvedTurn>,
    peers: BTreeMap<u64, MeshPeer>,
    pending: Vec<MeshEvent>,
    recv_buf: Vec<u8>,
}

impl MeshRtc {
    pub fn new(config: MeshConfig) -> Self {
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
        Self {
            crypto,
            host_ip,
            stun_addrs,
            turn_servers,
            peers: BTreeMap::new(),
            pending: Vec::new(),
            recv_buf: vec![0u8; 4096],
        }
    }

    pub fn add_peer(&mut self, peer_id: u64, initiator: bool, now: Instant) -> std::io::Result<()> {
        let (peer, offer_sdp) = MeshPeer::new(
            peer_id,
            initiator,
            self.crypto.clone(),
            self.host_ip,
            &self.stun_addrs,
            &self.turn_servers,
            now,
        )?;
        self.peers.insert(peer_id, peer);
        if let Some(sdp) = offer_sdp {
            self.pending.push(MeshEvent::Offer { peer_id, sdp });
        }
        Ok(())
    }

    pub fn remove_peer(&mut self, peer_id: u64) {
        self.peers.remove(&peer_id);
    }

    pub fn accept_offer(&mut self, peer_id: u64, sdp: &str, now: Instant) -> Result<(), String> {
        if !self.peers.contains_key(&peer_id) {
            self.add_peer(peer_id, false, now)
                .map_err(|e| format!("create peer {peer_id}: {e}"))?;
        }
        let peer = self.peers.get_mut(&peer_id).unwrap();
        let answer = peer.accept_offer(sdp, &mut self.pending)?;
        self.pending.push(MeshEvent::Answer {
            peer_id,
            sdp: answer,
        });
        Ok(())
    }

    pub fn accept_answer(&mut self, peer_id: u64, sdp: &str) -> Result<(), String> {
        let peer = self
            .peers
            .get_mut(&peer_id)
            .ok_or_else(|| format!("unknown peer {peer_id}"))?;
        peer.accept_answer(sdp, &mut self.pending)
    }

    pub fn add_remote_candidate(&mut self, peer_id: u64, candidate: &str) {
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.add_remote_candidate(candidate, &mut self.pending);
        }
    }

    /// Broadcasts a microphone Opus packet to all connected peers in `targets`
    /// (or all connected peers if `targets` is empty).
    pub fn send_voice(&mut self, packet: &AudioPacket, targets: &[u64]) {
        for (&id, peer) in &mut self.peers {
            if !targets.is_empty() && !targets.contains(&id) {
                continue;
            }
            peer.write_opus(peer.voice_mid, packet, &mut self.pending);
        }
    }

    /// Sends an encoded H.264 screen frame to specific watching peers.
    pub fn send_screen_video(&mut self, frame: &Frame, watchers: &[u64]) {
        for &id in watchers {
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.write_h264(peer.screen_video_mid, frame, &mut self.pending);
            }
        }
    }

    /// Sends an encoded H.264 camera frame to specific watching peers.
    pub fn send_camera_video(&mut self, frame: &Frame, watchers: &[u64]) {
        for &id in watchers {
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.write_h264(peer.camera_mid, frame, &mut self.pending);
            }
        }
    }

    /// Sends an encoded screen audio Opus packet to specific watching peers.
    pub fn send_screen_audio(&mut self, packet: &AudioPacket, watchers: &[u64]) {
        for &id in watchers {
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.write_opus(peer.screen_audio_mid, packet, &mut self.pending);
            }
        }
    }

    /// Polls every peer's UDP socket and str0m timers.
    pub fn poll(&mut self, now: Instant) -> (Vec<MeshEvent>, Instant) {
        let mut events = std::mem::take(&mut self.pending);
        let mut next_wake = now + Duration::from_millis(20);
        for peer in self.peers.values_mut() {
            peer.poll(now, &mut self.recv_buf, &mut events);
            if peer.next_timeout < next_wake {
                next_wake = peer.next_timeout;
            }
        }
        (events, next_wake)
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    /// Returns whether the P2P ICE/DTLS session with `peer_id` is connected.
    pub fn is_connected(&self, peer_id: u64) -> bool {
        self.peers.get(&peer_id).is_some_and(|p| p.connected)
    }

    /// Sends an RTCP PLI keyframe request on `peer_id`'s screen video track.
    pub fn request_screen_keyframe(&mut self, peer_id: u64) -> bool {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return false;
        };
        peer.request_screen_keyframe(&mut self.pending)
    }

    /// Sends an RTCP PLI keyframe request on `peer_id`'s camera video track.
    pub fn request_camera_keyframe(&mut self, peer_id: u64) -> bool {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return false;
        };
        peer.request_camera_keyframe(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_mesh_peers_exchange_voice_and_screen_video_over_loopback() {
        let now = Instant::now();
        let cfg = MeshConfig {
            stun_servers: Vec::new(),
            turn_servers: Vec::new(),
            host_ip: Some(Ipv4Addr::LOCALHOST),
        };
        let mut peer_a = MeshRtc::new(cfg.clone());
        let mut peer_b = MeshRtc::new(cfg);

        // Peer B joins after Peer A -> Peer B initiates the 4-transceiver offer.
        peer_a.add_peer(2, false, now).unwrap();
        peer_b.add_peer(1, true, now).unwrap();

        let (evs_b, _) = peer_b.poll(now);
        let offer = evs_b
            .iter()
            .find_map(|e| match e {
                MeshEvent::Offer { peer_id: 1, sdp } => Some(sdp.clone()),
                _ => None,
            })
            .expect("offer from B");
        assert_eq!(offer.matches("m=video").count(), 2);
        assert_eq!(offer.matches("m=audio").count(), 2);

        peer_a.accept_offer(2, &offer, now).unwrap();
        let (evs_a, _) = peer_a.poll(now);
        let answer = evs_a
            .iter()
            .find_map(|e| match e {
                MeshEvent::Answer { peer_id: 2, sdp } => Some(sdp.clone()),
                _ => None,
            })
            .expect("answer from A");
        peer_b.accept_answer(1, &answer).unwrap();

        let mut a_conn = false;
        let mut b_conn = false;
        let mut a_got_voice = false;
        let mut b_got_screen = false;
        let mut sent = false;
        let deadline = Instant::now() + Duration::from_secs(5);

        let opus_frame: Arc<[u8]> = Arc::from([0xF8u8, 0xFF, 0xFE].as_slice());
        let idr_frame: Arc<[u8]> = Arc::from(
            [
                0, 0, 0, 1, 0x67, 0x42, 0xE0, 0x1F, 0xDA, 0x05, 0x07, 0xE4, 0, 0, 0, 1, 0x68, 0xCE,
                0x3C, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x11, 0x22,
            ]
            .as_slice(),
        );

        while Instant::now() < deadline && !(a_got_voice && b_got_screen) {
            let t = Instant::now();
            for ev in peer_a.poll(t).0 {
                match ev {
                    MeshEvent::Connected { peer_id: 2 } => a_conn = true,
                    MeshEvent::AudioData {
                        peer_id: 2,
                        track: TrackKind::Voice,
                        ..
                    } => a_got_voice = true,
                    _ => {}
                }
            }
            for ev in peer_b.poll(t).0 {
                match ev {
                    MeshEvent::Connected { peer_id: 1 } => b_conn = true,
                    MeshEvent::VideoData {
                        peer_id: 1,
                        track: TrackKind::ScreenVideo,
                        codec: VideoCodec::H264,
                        ..
                    } => b_got_screen = true,
                    _ => {}
                }
            }
            if a_conn && b_conn && !sent {
                // B sends voice to A; A sends H.264 screen to B!
                peer_b.send_voice(
                    &AudioPacket {
                        data: opus_frame.clone(),
                        captured: t,
                        rtp_time_48khz: 960,
                    },
                    &[1],
                );
                peer_a.send_screen_video(
                    &Frame {
                        data: idr_frame.clone(),
                        keyframe: true,
                        captured: t,
                        rtp_time_90khz: 3000,
                    },
                    &[2],
                );
                sent = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(a_conn && b_conn, "both peers must connect");
        assert!(a_got_voice, "peer A must receive Opus voice from peer B");
        assert!(
            b_got_screen,
            "peer B must receive H.264 screen video from peer A"
        );
    }
}
