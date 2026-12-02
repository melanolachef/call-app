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
use str0m::media::MediaKind;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc, RtcError};

use crate::stun;

/// Events emitted by [`NativeReceiver::poll`].
#[derive(Clone, Debug)]
pub enum NativeRecvEvent {
    Answer {
        peer_id: u64,
        sdp: String,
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
    next_timeout: Instant,
}

impl RecvConn {
    fn from_offer(
        peer_id: u64,
        offer_sdp: &str,
        crypto: Arc<CryptoProvider>,
        host_ip: Ipv4Addr,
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

        let mut config = Rtc::builder()
            .set_crypto_provider(crypto)
            .clear_codecs()
            .enable_opus(true, false);
        config
            .codec_config()
            .add_h264(108.into(), Some(109.into()), true, 0x42e01f);
        config
            .codec_config()
            .add_h264(127.into(), Some(121.into()), true, 0x42001f);
        let mut rtc = config.build(now);
        let cand = Candidate::host(local_addr, Protocol::Udp)
            .map_err(|e| format!("host candidate: {e}"))?;
        rtc.add_local_candidate(cand);

        let mut conn = Self {
            peer_id,
            rtc,
            socket,
            local_addr,
            next_timeout: now,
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
        loop {
            match self.socket.recv_from(buf) {
                Ok((n, src)) => {
                    if let Ok(r) = Receive::new(Protocol::Udp, src, self.local_addr, &buf[..n]) {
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
    }

    fn drain(&mut self, out: &mut Vec<NativeRecvEvent>) {
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Transmit(t)) => {
                    let _ = self.socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Timeout(t)) => {
                    self.next_timeout = t;
                    return;
                }
                Ok(Output::Event(Event::Connected)) => {
                    out.push(NativeRecvEvent::Connected {
                        peer_id: self.peer_id,
                    });
                }
                Ok(Output::Event(Event::MediaData(data))) => match data.params.spec().codec {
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
                },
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

/// Manages incoming `{ native: ... }` H.264 streams from remote sharers.
pub struct NativeReceiver {
    crypto: Arc<CryptoProvider>,
    host_ip: Ipv4Addr,
    conns: BTreeMap<u64, RecvConn>,
    pending: Vec<NativeRecvEvent>,
    recv_buf: Vec<u8>,
}

impl NativeReceiver {
    pub fn new(host_ip: Option<Ipv4Addr>) -> Self {
        Self {
            crypto: Arc::new(crypto::from_feature_flags()),
            host_ip: host_ip.unwrap_or_else(stun::discover_host_ipv4),
            conns: BTreeMap::new(),
            pending: Vec::new(),
            recv_buf: vec![0u8; 4096],
        }
    }

    pub fn accept_offer(
        &mut self,
        peer_id: u64,
        offer_sdp: &str,
        now: Instant,
    ) -> Result<(), String> {
        let (conn, answer) =
            RecvConn::from_offer(peer_id, offer_sdp, self.crypto.clone(), self.host_ip, now)?;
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

    pub fn poll(&mut self, now: Instant) -> Vec<NativeRecvEvent> {
        let mut events = std::mem::take(&mut self.pending);
        for conn in self.conns.values_mut() {
            conn.poll(now, &mut self.recv_buf, &mut events);
        }
        events
    }
}
