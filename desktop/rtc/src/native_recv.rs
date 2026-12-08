//! Receiver side of `{ native: ... }` H.264 screen sharing (`str0m`).
//!
//! Used by the standalone native Slint app (`cpx-app`) to accept `sendonly`
//! offers emitted by Windows GPU sharers or `examples/interop` and hand
//! received H.264 Annex B frames to the native video decoder.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::change::SdpOffer;
use str0m::crypto::{self, CryptoProvider};
use str0m::format::Codec;
use str0m::media::{KeyframeRequestKind, MediaKind, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc, RtcError};

use crate::stun::{self, TransactionId};
use crate::turn::{self, ResolvedTurn, TurnClient, TurnEvent, TurnServer};

/// Events emitted by [`NativeReceiver::poll`].
#[derive(Clone, Debug)]
pub enum NativeRecvEvent {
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
    VideoFrame {
        peer_id: u64,
        data: Arc<[u8]>,
        rtp_time_90khz: u64,
    },
    AudioPacket {
        peer_id: u64,
        opus: Arc<[u8]>,
        rtp_time_48khz: u64,
    },
}

struct RecvConn {
    peer_id: u64,
    rtc: Rtc,
    socket: UdpSocket,
    local_addr: SocketAddr,
    sdp_mid: String,
    video_mid: Option<Mid>,
    connected: bool,
    next_timeout: Instant,
    stun_tx: Option<TransactionId>,
    srflx_found: bool,
    turn: Option<TurnClient>,
}

impl RecvConn {
    fn from_offer(
        peer_id: u64,
        offer_sdp: &str,
        crypto: Arc<CryptoProvider>,
        host_ip: Ipv4Addr,
        stun_addrs: &[SocketAddr],
        turn_servers: &[ResolvedTurn],
        now: Instant,
    ) -> Result<(Self, String), String> {
        let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(host_ip), 0))
            .map_err(|e| format!("udp bind: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("nonblocking: {e}"))?;
        let local_addr = socket
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;

        let config = Rtc::builder()
            .set_crypto_provider(crypto)
            .clear_codecs()
            .enable_opus(true, false)
            .enable_h264(true);
        let mut rtc = config.build(now);
        let cand = Candidate::host(local_addr, Protocol::Udp)
            .map_err(|e| format!("host candidate: {e}"))?;
        rtc.add_local_candidate(cand);

        let turn = if !host_ip.is_loopback() {
            turn_servers
                .first()
                .cloned()
                .map(|resolved| TurnClient::new(peer_id, resolved, now))
        } else {
            None
        };

        let sdp_mid = first_sdp_mid(offer_sdp).unwrap_or_else(|| "0".to_owned());

        let mut conn = Self {
            peer_id,
            rtc,
            socket,
            local_addr,
            sdp_mid,
            video_mid: None,
            connected: false,
            next_timeout: now,
            stun_tx: None,
            srflx_found: false,
            turn,
        };
        let mut ignored = Vec::new();
        conn.drain(&mut ignored);

        let offer = SdpOffer::from_sdp_string(offer_sdp)
            .map_err(|e| format!("invalid native offer: {e}"))?;
        let answer = conn
            .rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| format!("accept native offer: {e}"))?;
        conn.drain(&mut ignored);

        // Fire non-blocking STUN Binding Request(s) from the same UDP socket so
        // any NAT mapping matches our actual media socket.
        if !stun_addrs.is_empty() && !host_ip.is_loopback() {
            let tx = stun::new_transaction_id(peer_id);
            let req = stun::binding_request(tx);
            for &server in stun_addrs {
                let _ = conn.socket.send_to(&req, server);
            }
            conn.stun_tx = Some(tx);
        }

        // Kick off initial TURN Allocate request if configured.
        conn.flush_turn(now);

        Ok((conn, answer.to_sdp_string()))
    }

    fn add_candidate(&mut self, line: &str, out: &mut Vec<NativeRecvEvent>) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Ok(c) = Candidate::from_sdp_string(trimmed) {
            self.rtc.add_remote_candidate(c);
            self.drain(out);
        }
    }

    fn poll(&mut self, now: Instant, buf: &mut [u8], out: &mut Vec<NativeRecvEvent>) {
        self.flush_turn(now);
        loop {
            match self.socket.recv_from(buf) {
                Ok((n, src)) => {
                    let pkt = &buf[..n];
                    if let Some(tx) = self.stun_tx {
                        if !self.srflx_found {
                            if let Some(mapped) = stun::parse_binding_response(pkt, &tx) {
                                self.srflx_found = true;
                                self.add_srflx_candidate(mapped, out);
                                continue;
                            }
                        }
                    }
                    if let Some(turn) = self.turn.as_mut() {
                        match turn.handle_packet(src, pkt, now) {
                            TurnEvent::Allocated(relayed) => {
                                self.flush_turn(now);
                                self.add_relayed_candidate(relayed, out);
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
                    if let Ok(r) = Receive::new(Protocol::Udp, src, self.local_addr, pkt) {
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

    fn add_relayed_candidate(&mut self, relayed: SocketAddr, out: &mut Vec<NativeRecvEvent>) {
        let Ok(cand) = Candidate::relayed(relayed, self.local_addr, Protocol::Udp) else {
            return;
        };
        let sdp_line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(out);
            out.push(NativeRecvEvent::LocalCandidate {
                peer_id: self.peer_id,
                candidate: sdp_line,
                sdp_mid: self.sdp_mid.clone(),
                sdp_mline_index: 0,
            });
        }
    }

    fn add_srflx_candidate(&mut self, mapped: SocketAddr, out: &mut Vec<NativeRecvEvent>) {
        if mapped == self.local_addr {
            return;
        }
        let Ok(cand) = Candidate::server_reflexive(mapped, self.local_addr, Protocol::Udp) else {
            return;
        };
        let sdp_line = cand.to_sdp_string();
        if self.rtc.add_local_candidate(cand).is_some() {
            self.drain(out);
            out.push(NativeRecvEvent::LocalCandidate {
                peer_id: self.peer_id,
                candidate: sdp_line,
                sdp_mid: self.sdp_mid.clone(),
                sdp_mline_index: 0,
            });
        }
    }

    fn drain(&mut self, out: &mut Vec<NativeRecvEvent>) {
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
                Ok(Output::Event(Event::MediaAdded(ma))) => {
                    if ma.kind == MediaKind::Video && self.video_mid.is_none() {
                        self.video_mid = Some(ma.mid);
                    }
                }
                Ok(Output::Event(Event::Connected)) => {
                    self.connected = true;
                    if let Some(mid) = self.video_mid {
                        if let Some(mut writer) = self.rtc.writer(mid) {
                            let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
                        }
                    }
                    out.push(NativeRecvEvent::Connected {
                        peer_id: self.peer_id,
                    });
                }
                Ok(Output::Event(Event::MediaData(data))) => {
                    if data.params.spec().codec.kind() == MediaKind::Video
                        && self.video_mid.is_none()
                    {
                        self.video_mid = Some(data.mid);
                    }
                    match data.params.spec().codec {
                        Codec::H264 => out.push(NativeRecvEvent::VideoFrame {
                            peer_id: self.peer_id,
                            data: data.data,
                            rtp_time_90khz: data.time.numer(),
                        }),
                        Codec::Opus => out.push(NativeRecvEvent::AudioPacket {
                            peer_id: self.peer_id,
                            opus: data.data,
                            rtp_time_48khz: data.time.numer(),
                        }),
                        _ if data.params.spec().codec.kind() == MediaKind::Video => {
                            out.push(NativeRecvEvent::VideoFrame {
                                peer_id: self.peer_id,
                                data: data.data,
                                rtp_time_90khz: data.time.numer(),
                            });
                        }
                        _ => {}
                    }
                }
                Ok(Output::Event(_)) => {}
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
}

fn first_sdp_mid(sdp: &str) -> Option<String> {
    sdp.lines()
        .find_map(|line| line.trim().strip_prefix("a=mid:"))
        .map(str::to_owned)
}

/// Manages incoming `{ native: ... }` H.264 streams from remote sharers.
pub struct NativeReceiver {
    crypto: Arc<CryptoProvider>,
    host_ip: Ipv4Addr,
    stun_addrs: Vec<SocketAddr>,
    turn_servers: Vec<ResolvedTurn>,
    conns: BTreeMap<u64, RecvConn>,
    pending: Vec<NativeRecvEvent>,
    recv_buf: Vec<u8>,
}

impl NativeReceiver {
    pub fn new(host_ip: Option<Ipv4Addr>) -> Self {
        Self {
            crypto: Arc::new(crypto::from_feature_flags()),
            host_ip: host_ip.unwrap_or_else(stun::discover_host_ipv4),
            stun_addrs: Vec::new(),
            turn_servers: Vec::new(),
            conns: BTreeMap::new(),
            pending: Vec::new(),
            recv_buf: vec![0u8; 4096],
        }
    }

    pub fn set_ice_servers(&mut self, stun_servers: &[String], turn_servers: &[TurnServer]) {
        self.stun_addrs = stun_servers
            .iter()
            .filter_map(|u| stun::resolve_stun_server(u))
            .collect();
        self.turn_servers = turn_servers
            .iter()
            .filter_map(turn::resolve_turn_server)
            .collect();
    }

    pub fn accept_offer(
        &mut self,
        peer_id: u64,
        offer_sdp: &str,
        now: Instant,
    ) -> Result<(), String> {
        let (conn, answer) = RecvConn::from_offer(
            peer_id,
            offer_sdp,
            self.crypto.clone(),
            self.host_ip,
            &self.stun_addrs,
            &self.turn_servers,
            now,
        )?;
        self.conns.insert(peer_id, conn);
        self.pending.push(NativeRecvEvent::Answer {
            peer_id,
            sdp: answer,
        });
        Ok(())
    }

    pub fn add_candidate(&mut self, peer_id: u64, candidate: &str) {
        if let Some(conn) = self.conns.get_mut(&peer_id) {
            conn.add_candidate(candidate, &mut self.pending);
        }
    }

    pub fn close(&mut self, peer_id: u64) {
        self.conns.remove(&peer_id);
    }

    pub fn is_connected(&self, peer_id: u64) -> bool {
        self.conns.get(&peer_id).is_some_and(|c| c.connected)
    }

    pub fn request_keyframe(&mut self, peer_id: u64) -> bool {
        let Some(conn) = self.conns.get_mut(&peer_id) else {
            return false;
        };
        let (true, Some(mid)) = (conn.connected, conn.video_mid) else {
            return false;
        };
        let Some(mut writer) = conn.rtc.writer(mid) else {
            return false;
        };
        let ok = writer
            .request_keyframe(None, KeyframeRequestKind::Pli)
            .is_ok();
        conn.drain(&mut self.pending);
        ok
    }

    pub fn clear(&mut self) {
        self.conns.clear();
        self.pending.clear();
    }

    pub fn poll(&mut self, now: Instant) -> Vec<NativeRecvEvent> {
        let mut events = std::mem::take(&mut self.pending);
        for conn in self.conns.values_mut() {
            conn.poll(now, &mut self.recv_buf, &mut events);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioPacket, Frame, ScreenSender, ShareConfig, SignalEvent, Str0mSender};

    #[test]
    fn receives_h264_and_opus_from_str0m_sender_over_loopback() {
        let cfg = ShareConfig {
            enable_audio: true,
            stun_servers: Vec::new(),
            turn_servers: Vec::new(),
            host_ip: Some(Ipv4Addr::LOCALHOST),
            ..ShareConfig::default()
        };
        let mut sender = Str0mSender::new(cfg);
        let mut receiver = NativeReceiver::new(Some(Ipv4Addr::LOCALHOST));

        let start = Instant::now();
        sender.add_viewer(7, start).unwrap();

        let mut connected_sender = false;
        let mut connected_receiver = false;
        let mut got_video = false;
        let mut got_audio = false;
        let mut pushed_media = false;

        // Minimal Annex B SPS + PPS + IDR NAL so str0m packetizes H.264 cleanly.
        let fake_idr: Arc<[u8]> = Arc::from(vec![
            0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1,
            0x65, 0x88, 0x84, 0x21, 0xa0,
        ]);
        let fake_opus: Arc<[u8]> = Arc::from(vec![0xf8, 0xff, 0xfe]);

        for _ in 0..400 {
            let now = Instant::now();
            let (sender_events, _) = sender.poll(now);
            for ev in sender_events {
                match ev {
                    SignalEvent::Offer { peer_id, sdp } => {
                        receiver.accept_offer(peer_id, &sdp, now).unwrap();
                    }
                    SignalEvent::LocalCandidate {
                        peer_id, candidate, ..
                    } => {
                        receiver.add_candidate(peer_id, &candidate);
                    }
                    SignalEvent::Connected { .. } => connected_sender = true,
                    _ => {}
                }
            }
            for ev in receiver.poll(now) {
                match ev {
                    NativeRecvEvent::Answer { peer_id, sdp } => {
                        sender.accept_answer(peer_id, &sdp).unwrap();
                    }
                    NativeRecvEvent::LocalCandidate {
                        peer_id, candidate, ..
                    } => {
                        sender.add_remote_candidate(peer_id, &candidate);
                    }
                    NativeRecvEvent::Connected { .. } => connected_receiver = true,
                    NativeRecvEvent::VideoFrame { data, .. } if !data.is_empty() => {
                        got_video = true;
                    }
                    NativeRecvEvent::AudioPacket { opus, .. } if !opus.is_empty() => {
                        got_audio = true;
                    }
                    _ => {}
                }
            }
            if connected_sender && connected_receiver && !pushed_media {
                let frame = Frame {
                    data: fake_idr.clone(),
                    keyframe: true,
                    captured: now,
                    rtp_time_90khz: 90_000,
                };
                sender.push_frame(&frame);
                let pkt = AudioPacket {
                    data: fake_opus.clone(),
                    captured: now,
                    rtp_time_48khz: 48_000,
                };
                sender.push_audio(&pkt);
                pushed_media = true;
            }
            if got_video && got_audio {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(connected_sender, "sender never connected");
        assert!(connected_receiver, "receiver never connected");
        assert!(got_video, "receiver did not receive H.264 video frame");
        assert!(got_audio, "receiver did not receive Opus audio packet");
    }
}
