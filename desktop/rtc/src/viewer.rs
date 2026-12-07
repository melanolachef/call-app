//! Per-viewer str0m `Rtc` connection + UDP socket.
//!
//! Upholds str0m's strict single-mutation invariant: every `&mut Rtc`
//! operation is immediately followed by `drain()` until `Output::Timeout`.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::bwe::{Bitrate, BweKind};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::crypto::CryptoProvider;
use str0m::format::Codec;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcError};

use crate::stun::{self, TransactionId};
use crate::turn::{ResolvedTurn, TurnClient, TurnEvent};
use crate::{AudioPacket, Frame, SignalEvent};

/// Events emitted by a single `Viewer` up to `Str0mSender`.
#[derive(Debug)]
pub(crate) enum ViewerEvent {
    LocalCandidate { candidate: String, sdp_mid: String },
    Connected,
    Disconnected,
    KeyframeRequested,
}

/// Warmup window after a viewer connects before its TWCC estimate can pull
/// down the shared encoder bitrate (prevents a freshly joining viewer's cold
/// slow-start from stuttering viewers already watching smoothly).
const VIEWER_BWE_WARMUP: Duration = Duration::from_secs(4);

pub(crate) struct Viewer {
    pub peer_id: u64,
    rtc: Rtc,
    socket: UdpSocket,
    local_addr: SocketAddr,
    mid: Mid,
    audio_mid: Option<Mid>,
    pending: Option<SdpPendingOffer>,
    /// Negotiated H.264 payload type once the browser's answer arrives.
    h264_pt: Option<Pt>,
    /// Negotiated Opus payload type when screen audio is enabled.
    opus_pt: Option<Pt>,
    pub connected: bool,
    connected_at: Option<Instant>,
    /// Until a viewer receives its first IDR keyframe, P-frames are skipped so
    /// the decoder never starts on a broken reference picture.
    needs_keyframe: bool,
    /// Latest TWCC estimate (bits/s) while `can_probe == true`.
    pub estimate_bps: Option<u64>,
    pub next_timeout: Instant,
    /// In-flight STUN Binding Request for srflx discovery.
    stun_tx: Option<TransactionId>,
    srflx_found: bool,
    /// Optional UDP TURN allocation client for relayed connectivity behind NAT.
    turn: Option<TurnClient>,
}

pub(crate) struct ViewerParams<'a> {
    pub crypto: Arc<CryptoProvider>,
    pub host_ip: Ipv4Addr,
    pub initial_bitrate: u32,
    pub min_bitrate: u32,
    pub max_bitrate: u32,
    pub enable_audio: bool,
    pub stun_addrs: &'a [SocketAddr],
    pub turn_servers: &'a [ResolvedTurn],
}

impl Viewer {
    pub fn new(
        peer_id: u64,
        params: ViewerParams<'_>,
        now: Instant,
    ) -> std::io::Result<(Self, String)> {
        let ViewerParams {
            crypto,
            host_ip,
            initial_bitrate,
            min_bitrate,
            max_bitrate,
            enable_audio,
            stun_addrs,
            turn_servers,
        } = params;
        let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(host_ip), 0))?;
        socket.set_nonblocking(true)?;
        let local_addr = socket.local_addr()?;

        let mut config = Rtc::builder()
            .set_crypto_provider(crypto)
            .clear_codecs()
            .enable_bwe(Some(Bitrate::bps(initial_bitrate as u64)));
        if enable_audio {
            config = config.enable_opus(true, false);
        }
        // Constrained Baseline (42e01f) and Baseline (42001f) with packetization-mode=1
        // and level-asymmetry-allowed=1: accepted by Chrome, Edge, Safari and Firefox
        // (when OpenH264 is present).
        config
            .codec_config()
            .add_h264(108.into(), Some(109.into()), true, 0x42e01f);
        config
            .codec_config()
            .add_h264(127.into(), Some(121.into()), true, 0x42001f);
        let mut rtc = config.build(now);

        let host_cand = Candidate::host(local_addr, Protocol::Udp)
            .map_err(|e| std::io::Error::other(format!("host candidate: {e}")))?;
        rtc.add_local_candidate(host_cand);

        let turn = if !host_ip.is_loopback() {
            turn_servers
                .first()
                .cloned()
                .map(|resolved| TurnClient::new(peer_id, resolved, now))
        } else {
            None
        };

        let mut viewer = Self {
            peer_id,
            rtc,
            socket,
            local_addr,
            mid: Mid::new(),
            audio_mid: None,
            pending: None,
            h264_pt: None,
            opus_pt: None,
            connected: false,
            connected_at: None,
            needs_keyframe: true,
            estimate_bps: None,
            next_timeout: now,
            stun_tx: None,
            srflx_found: false,
            turn,
        };
        // Drain after add_local_candidate before the next mutation.
        let mut ignored = Vec::new();
        viewer.drain(&mut ignored);

        // Configure desired probing range for GCC.
        viewer.rtc.bwe().set_bitrate(
            Bitrate::bps(min_bitrate as u64),
            Bitrate::bps(max_bitrate as u64),
        );
        viewer.drain(&mut ignored);

        // Create the sendonly video (and optional screen audio) m-lines and SDP offer.
        let (mid, audio_mid, sdp, pending) = {
            let mut api = viewer.rtc.sdp_api();
            let mid = api.add_media(MediaKind::Video, Direction::SendOnly, None, None, None);
            let audio_mid = enable_audio
                .then(|| api.add_media(MediaKind::Audio, Direction::SendOnly, None, None, None));
            let (offer, pending) = api.apply().expect("adding media produces an offer");
            (mid, audio_mid, offer.to_sdp_string(), pending)
        };
        viewer.mid = mid;
        viewer.audio_mid = audio_mid;
        viewer.pending = Some(pending);
        viewer.drain(&mut ignored);

        // Fire non-blocking STUN Binding Request(s) from the same UDP socket so
        // any NAT mapping matches our actual media socket.
        if !stun_addrs.is_empty() && !host_ip.is_loopback() {
            let tx = stun::new_transaction_id(peer_id);
            let req = stun::binding_request(tx);
            for &server in stun_addrs {
                let _ = viewer.socket.send_to(&req, server);
            }
            viewer.stun_tx = Some(tx);
        }

        // Kick off initial TURN Allocate request if configured.
        viewer.flush_turn(now);

        Ok((viewer, sdp))
    }

    /// Returns this viewer's TWCC estimate only after the initial connection
    /// warmup so a newly joining viewer doesn't drag down existing viewers.
    pub fn mature_estimate_bps(&self, now: Instant) -> Option<u64> {
        if !self.connected {
            return None;
        }
        let connected_at = self.connected_at?;
        if now.saturating_duration_since(connected_at) < VIEWER_BWE_WARMUP {
            return None;
        }
        self.estimate_bps
    }

    pub fn set_bwe_bounds(
        &mut self,
        min_bitrate: u32,
        max_bitrate: u32,
        events: &mut Vec<ViewerEvent>,
    ) {
        self.rtc.bwe().set_bitrate(
            Bitrate::bps(min_bitrate as u64),
            Bitrate::bps(max_bitrate as u64),
        );
        self.drain(events);
    }

    /// Applies the remote browser's SDP answer. Returns `Ok(true)` if H.264
    /// was accepted, or `Ok(false)` if the browser rejected H.264 (caller
    /// should emit `Unsupported` and fall back to the WebView path).
    pub fn accept_answer(
        &mut self,
        sdp: &str,
        events: &mut Vec<ViewerEvent>,
    ) -> Result<bool, String> {
        let pending = self
            .pending
            .take()
            .ok_or_else(|| "no pending offer for this viewer".to_owned())?;
        let answer =
            SdpAnswer::from_sdp_string(sdp).map_err(|e| format!("invalid SDP answer: {e}"))?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| format!("accept_answer failed: {e}"))?;
        self.drain(events);

        let pt = self.rtc.writer(self.mid).and_then(|w| {
            w.payload_params()
                .find(|p| p.spec().codec == Codec::H264)
                .map(|p| p.pt())
        });
        self.h264_pt = pt;
        self.opus_pt = self.audio_mid.and_then(|amid| {
            self.rtc.writer(amid).and_then(|w| {
                w.payload_params()
                    .find(|p| p.spec().codec == Codec::Opus)
                    .map(|p| p.pt())
            })
        });
        Ok(pt.is_some())
    }

    /// Adds a trickled remote ICE candidate from the browser. Empty strings
    /// (end-of-candidates) and unsupported transports (e.g. mDNS `.local`
    /// hostnames) are ignored gracefully.
    pub fn add_remote_candidate(&mut self, candidate: &str, events: &mut Vec<ViewerEvent>) {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(parsed) = Candidate::from_sdp_string(trimmed) {
            self.rtc.add_remote_candidate(parsed);
            self.drain(events);
        }
    }

    /// Pushes one Annex B H.264 access unit to this viewer. Returns `true` if
    /// written to str0m.
    pub fn push_frame(&mut self, frame: &Frame, events: &mut Vec<ViewerEvent>) -> bool {
        if !self.connected {
            return false;
        }
        let Some(pt) = self.h264_pt else {
            return false;
        };
        if self.needs_keyframe {
            if !frame.keyframe {
                return false;
            }
            self.needs_keyframe = false;
        }
        let Some(writer) = self.rtc.writer(self.mid) else {
            return false;
        };
        let wrote = writer
            .write(
                pt,
                frame.captured,
                MediaTime::from_90khz(frame.rtp_time_90khz),
                frame.data.clone(),
            )
            .is_ok();
        // Always drain right after `writer.write` (single-mutation invariant).
        self.drain(events);
        wrote
    }

    /// Pushes one encoded Opus audio frame (48 kHz) when screen audio is active.
    pub fn push_audio(&mut self, packet: &AudioPacket, events: &mut Vec<ViewerEvent>) -> bool {
        if !self.connected {
            return false;
        }
        let (Some(amid), Some(pt)) = (self.audio_mid, self.opus_pt) else {
            return false;
        };
        let Some(writer) = self.rtc.writer(amid) else {
            return false;
        };
        let wrote = writer
            .write(
                pt,
                packet.captured,
                MediaTime::new(packet.rtp_time_48khz, Frequency::FORTY_EIGHT_KHZ),
                packet.data.clone(),
            )
            .is_ok();
        self.drain(events);
        wrote
    }

    /// Reads all queued UDP packets and advances timeouts if due.
    pub fn poll(&mut self, now: Instant, buf: &mut [u8], events: &mut Vec<ViewerEvent>) {
        self.flush_turn(now);
        loop {
            match self.socket.recv_from(buf) {
                Ok((n, source)) => {
                    let pkt = &buf[..n];
                    // Intercept our own STUN Binding Response before handing to str0m.
                    if let Some(tx) = self.stun_tx {
                        if !self.srflx_found {
                            if let Some(mapped) = stun::parse_binding_response(pkt, &tx) {
                                self.srflx_found = true;
                                self.add_srflx_candidate(mapped, events);
                                continue;
                            }
                        }
                    }
                    // Intercept TURN control responses and relayed Data Indications.
                    if let Some(turn) = self.turn.as_mut() {
                        match turn.handle_packet(source, pkt, now) {
                            TurnEvent::Allocated(relayed) => {
                                self.flush_turn(now);
                                self.add_relayed_candidate(relayed, events);
                                continue;
                            }
                            TurnEvent::Data { peer, data } => {
                                if let Some(relayed) =
                                    self.turn.as_ref().and_then(|t| t.relayed_addr())
                                {
                                    if let Ok(recv) =
                                        Receive::new(Protocol::Udp, peer, relayed, &data)
                                    {
                                        let _ = self.rtc.handle_input(Input::Receive(now, recv));
                                        self.drain(events);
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
                    if let Ok(recv) = Receive::new(Protocol::Udp, source, self.local_addr, pkt) {
                        let _ = self.rtc.handle_input(Input::Receive(now, recv));
                        self.drain(events);
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                // Windows raises ConnectionReset (10054) on UDP after an ICMP port unreachable;
                // ignore it so a single unreachable remote candidate doesn't kill the socket.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => break,
            }
        }

        if now >= self.next_timeout {
            let _ = self.rtc.handle_input(Input::Timeout(now));
            self.drain(events);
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

    fn add_relayed_candidate(&mut self, relayed: SocketAddr, events: &mut Vec<ViewerEvent>) {
        let Ok(cand) = Candidate::relayed(relayed, self.local_addr, Protocol::Udp) else {
            return;
        };
        let sdp_line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(events);
            events.push(ViewerEvent::LocalCandidate {
                candidate: sdp_line,
                sdp_mid: self.mid.to_string(),
            });
        }
    }

    fn add_srflx_candidate(&mut self, mapped: SocketAddr, events: &mut Vec<ViewerEvent>) {
        if mapped == self.local_addr {
            return;
        }
        let Ok(cand) = Candidate::server_reflexive(mapped, self.local_addr, Protocol::Udp) else {
            return;
        };
        let sdp_line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(events);
            events.push(ViewerEvent::LocalCandidate {
                candidate: sdp_line,
                sdp_mid: self.mid.to_string(),
            });
        }
    }

    fn drain(&mut self, events: &mut Vec<ViewerEvent>) {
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
                Ok(Output::Event(ev)) => self.handle_event(ev, events),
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

    fn handle_event(&mut self, ev: Event, events: &mut Vec<ViewerEvent>) {
        match ev {
            Event::Connected => {
                if !self.connected {
                    self.connected = true;
                    self.connected_at = Some(Instant::now());
                    self.needs_keyframe = true;
                    events.push(ViewerEvent::Connected);
                    // Ask the encoder for an immediate IDR so the viewer gets a picture right away.
                    events.push(ViewerEvent::KeyframeRequested);
                }
            }
            Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                if self.connected {
                    self.connected = false;
                    self.connected_at = None;
                    self.estimate_bps = None;
                    events.push(ViewerEvent::Disconnected);
                }
            }
            Event::KeyframeRequest(_) => {
                events.push(ViewerEvent::KeyframeRequested);
            }
            Event::EgressBitrateEstimate(BweKind::Twcc {
                estimate,
                can_probe,
            }) => {
                if can_probe {
                    self.estimate_bps = Some(estimate.as_u64());
                } else {
                    self.estimate_bps = None;
                }
            }
            _ => {}
        }
    }

    pub fn to_signal_events(
        &self,
        local: Vec<ViewerEvent>,
        out: &mut Vec<SignalEvent>,
        need_kf: &mut bool,
    ) {
        for ev in local {
            match ev {
                ViewerEvent::LocalCandidate { candidate, sdp_mid } => {
                    out.push(SignalEvent::LocalCandidate {
                        peer_id: self.peer_id,
                        candidate,
                        sdp_mid,
                        sdp_mline_index: 0,
                    });
                }
                ViewerEvent::Connected => out.push(SignalEvent::Connected {
                    peer_id: self.peer_id,
                }),
                ViewerEvent::Disconnected => out.push(SignalEvent::Disconnected {
                    peer_id: self.peer_id,
                }),
                ViewerEvent::KeyframeRequested => *need_kf = true,
            }
        }
    }
}
