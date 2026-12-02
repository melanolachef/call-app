//! Minimal sans-IO RFC 5766 TURN UDP client (long-term credentials).
//!
//! Enables `cpx-rtc` to obtain a relayed ICE candidate (`typ relay`) and wrap
//! outgoing/incoming UDP datagrams in TURN `Send` / `Data` indications when a
//! direct P2P path is blocked by symmetric NAT or firewalls.
//!
//! Pure Rust with zero external dependencies (includes compact RFC 1321 MD5
//! and RFC 2104/3174 HMAC-SHA1 for STUN `MESSAGE-INTEGRITY`).

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::stun::{self, TransactionId};

const MAGIC_COOKIE: u32 = 0x2112_A442;

// TURN / STUN message types (RFC 5389 / RFC 5766).
const ALLOCATE_REQUEST: u16 = 0x0003;
const ALLOCATE_SUCCESS: u16 = 0x0103;
const ALLOCATE_ERROR: u16 = 0x0113;
const REFRESH_REQUEST: u16 = 0x0004;
const REFRESH_SUCCESS: u16 = 0x0104;
const SEND_INDICATION: u16 = 0x0016;
const DATA_INDICATION: u16 = 0x0017;
const CREATE_PERMISSION_REQUEST: u16 = 0x0008;
const CREATE_PERMISSION_SUCCESS: u16 = 0x0108;

// Attributes.
const ATTR_USERNAME: u16 = 0x0006;
const ATTR_MESSAGE_INTEGRITY: u16 = 0x0008;
const ATTR_ERROR_CODE: u16 = 0x0009;
const ATTR_LIFETIME: u16 = 0x000D;
const ATTR_XOR_PEER_ADDRESS: u16 = 0x0012;
const ATTR_DATA: u16 = 0x0013;
const ATTR_REALM: u16 = 0x0014;
const ATTR_NONCE: u16 = 0x0015;
const ATTR_XOR_RELAYED_ADDRESS: u16 = 0x0016;
const ATTR_REQUESTED_TRANSPORT: u16 = 0x0019;

const UDP_TRANSPORT: [u8; 4] = [17, 0, 0, 0];
const DEFAULT_LIFETIME_SECS: u32 = 600;
const PERMISSION_TTL: Duration = Duration::from_secs(240);
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// TURN server credentials from `/api/ice` or `welcome.ice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnServer {
    pub url: String,
    pub username: String,
    pub credential: String,
}

/// Resolved UDP TURN server entry.
#[derive(Clone, Debug)]
pub struct ResolvedTurn {
    pub addr: SocketAddr,
    pub username: String,
    pub credential: String,
}

/// Parses a UDP TURN URL (`turn:host[:port][?transport=udp]`) and resolves its
/// IPv4 socket address. Rejects `turns:` and `?transport=tcp` (UDP only here).
pub fn resolve_turn_server(server: &TurnServer) -> Option<ResolvedTurn> {
    let trimmed = server.url.trim();
    let rest = trimmed.strip_prefix("turn:")?;
    let mut parts = rest.splitn(2, '?');
    let host_port = parts.next()?;
    if let Some(query) = parts.next() {
        if query.contains("transport=tcp") {
            return None;
        }
    }
    let with_port = if host_port.contains(':') {
        host_port.to_owned()
    } else {
        format!("{host_port}:3478")
    };
    let addr = with_port.to_socket_addrs().ok()?.find(|a| a.is_ipv4())?;
    Some(ResolvedTurn {
        addr,
        username: server.username.clone(),
        credential: server.credential.clone(),
    })
}

/// Events produced by [`TurnClient::handle_packet`].
#[derive(Debug, PartialEq, Eq)]
pub enum TurnEvent {
    /// TURN allocation succeeded; register `relayed` as a local ICE candidate.
    Allocated(SocketAddr),
    /// Unwrapped UDP payload relayed from `peer` via the TURN server.
    Data { peer: SocketAddr, data: Vec<u8> },
    /// Handled internally (e.g. 401 challenge retry or permission ack).
    Handled,
    /// Packet did not belong to this TURN client.
    Ignored,
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Initial,
    Authenticating,
    Allocated,
}

/// Sans-IO UDP TURN allocation client for one media UDP socket.
pub struct TurnClient {
    server: SocketAddr,
    username: String,
    credential: String,
    realm: Option<String>,
    nonce: Option<String>,
    state: State,
    relayed: Option<SocketAddr>,
    alloc_tx: Option<TransactionId>,
    refresh_tx: Option<TransactionId>,
    next_alloc_retry: Instant,
    next_refresh: Option<Instant>,
    permissions: HashMap<IpAddr, Instant>,
    pending_outbound: Vec<Vec<u8>>,
    peer_id: u64,
}

impl TurnClient {
    pub fn new(peer_id: u64, resolved: ResolvedTurn, now: Instant) -> Self {
        let mut client = Self {
            server: resolved.addr,
            username: resolved.username,
            credential: resolved.credential,
            realm: None,
            nonce: None,
            state: State::Initial,
            relayed: None,
            alloc_tx: None,
            refresh_tx: None,
            next_alloc_retry: now,
            next_refresh: None,
            permissions: HashMap::new(),
            pending_outbound: Vec::new(),
            peer_id,
        };
        client.send_allocate(now);
        client
    }

    pub fn server_addr(&self) -> SocketAddr {
        self.server
    }

    pub fn relayed_addr(&self) -> Option<SocketAddr> {
        self.relayed
    }

    /// Ensures a TURN CreatePermission exists for `peer`'s IP and returns a
    /// `Send Indication` wrapping `payload` for the TURN server.
    pub fn wrap_send(&mut self, peer: SocketAddr, payload: &[u8], now: Instant) -> Option<Vec<u8>> {
        if self.state != State::Allocated {
            return None;
        }
        self.ensure_permission(peer, now);
        Some(build_send_indication(self.peer_id, peer, payload))
    }

    /// Requests a CreatePermission if missing or expiring soon.
    pub fn ensure_permission(&mut self, peer: SocketAddr, now: Instant) {
        if self.state != State::Allocated {
            return;
        }
        let needs = match self.permissions.get(&peer.ip()) {
            Some(&exp) => now >= exp,
            None => true,
        };
        if needs {
            self.permissions.insert(peer.ip(), now + PERMISSION_TTL);
            let tx = stun::new_transaction_id(self.peer_id);
            let pkt = self.build_signed_request(
                CREATE_PERMISSION_REQUEST,
                tx,
                &[(ATTR_XOR_PEER_ADDRESS, &encode_xor_addr(peer, &tx))],
            );
            self.pending_outbound.push(pkt);
        }
    }

    /// Drains queued TURN control packets (Allocate, Refresh, CreatePermission)
    /// to be transmitted to [`Self::server_addr`].
    pub fn poll(&mut self, now: Instant) -> Vec<Vec<u8>> {
        match self.state {
            State::Initial | State::Authenticating if now >= self.next_alloc_retry => {
                self.send_allocate(now);
            }
            State::Allocated => {
                if let Some(refresh_at) = self.next_refresh {
                    if now >= refresh_at {
                        self.send_refresh(now);
                    }
                }
            }
            _ => {}
        }
        std::mem::take(&mut self.pending_outbound)
    }

    /// Processes a UDP packet arriving from `from`.
    pub fn handle_packet(&mut self, from: SocketAddr, pkt: &[u8], now: Instant) -> TurnEvent {
        if from != self.server || pkt.len() < 20 {
            return TurnEvent::Ignored;
        }
        let msg_type = u16::from_be_bytes([pkt[0], pkt[1]]);
        let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
        let cookie = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        if cookie != MAGIC_COOKIE || 20 + msg_len > pkt.len() {
            return TurnEvent::Ignored;
        }
        let mut tx = [0u8; 12];
        tx.copy_from_slice(&pkt[8..20]);
        let attrs = parse_attrs(&pkt[20..20 + msg_len]);

        match msg_type {
            ALLOCATE_ERROR if self.alloc_tx == Some(tx) => {
                let code = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_ERROR_CODE)
                    .and_then(|(_, v)| parse_error_code(v));
                if matches!(code, Some(401 | 438)) {
                    let realm = attrs
                        .iter()
                        .find(|(t, _)| *t == ATTR_REALM)
                        .and_then(|(_, v)| std::str::from_utf8(v).ok())
                        .map(str::to_owned);
                    let nonce = attrs
                        .iter()
                        .find(|(t, _)| *t == ATTR_NONCE)
                        .and_then(|(_, v)| std::str::from_utf8(v).ok())
                        .map(str::to_owned);
                    if let (Some(r), Some(n)) = (realm, nonce) {
                        self.realm = Some(r);
                        self.nonce = Some(n);
                        self.state = State::Authenticating;
                        self.send_allocate(now);
                    }
                }
                TurnEvent::Handled
            }
            ALLOCATE_SUCCESS if self.alloc_tx == Some(tx) => {
                let relayed = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_XOR_RELAYED_ADDRESS)
                    .and_then(|(_, v)| parse_xor_addr(v, &tx));
                let lifetime = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_LIFETIME)
                    .and_then(|(_, v)| {
                        (v.len() >= 4).then(|| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
                    })
                    .unwrap_or(DEFAULT_LIFETIME_SECS);
                if let Some(addr) = relayed {
                    self.relayed = Some(addr);
                    self.state = State::Allocated;
                    self.next_refresh =
                        Some(now + Duration::from_secs((lifetime / 2).max(30) as u64));
                    return TurnEvent::Allocated(addr);
                }
                TurnEvent::Handled
            }
            REFRESH_SUCCESS if self.refresh_tx == Some(tx) => {
                let lifetime = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_LIFETIME)
                    .and_then(|(_, v)| {
                        (v.len() >= 4).then(|| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
                    })
                    .unwrap_or(DEFAULT_LIFETIME_SECS);
                self.next_refresh = Some(now + Duration::from_secs((lifetime / 2).max(30) as u64));
                TurnEvent::Handled
            }
            CREATE_PERMISSION_SUCCESS => TurnEvent::Handled,
            DATA_INDICATION => {
                let peer = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_XOR_PEER_ADDRESS)
                    .and_then(|(_, v)| parse_xor_addr(v, &tx));
                let data = attrs
                    .iter()
                    .find(|(t, _)| *t == ATTR_DATA)
                    .map(|(_, v)| v.to_vec());
                if let (Some(peer), Some(data)) = (peer, data) {
                    TurnEvent::Data { peer, data }
                } else {
                    TurnEvent::Handled
                }
            }
            _ => TurnEvent::Ignored,
        }
    }

    fn send_allocate(&mut self, now: Instant) {
        let tx = stun::new_transaction_id(self.peer_id);
        self.alloc_tx = Some(tx);
        self.next_alloc_retry = now + RETRY_INTERVAL;
        let pkt = if self.realm.is_some() && self.nonce.is_some() {
            self.build_signed_request(
                ALLOCATE_REQUEST,
                tx,
                &[(ATTR_REQUESTED_TRANSPORT, &UDP_TRANSPORT)],
            )
        } else {
            build_message(
                ALLOCATE_REQUEST,
                tx,
                &[(ATTR_REQUESTED_TRANSPORT, &UDP_TRANSPORT)],
            )
        };
        self.pending_outbound.push(pkt);
    }

    fn send_refresh(&mut self, now: Instant) {
        let tx = stun::new_transaction_id(self.peer_id);
        self.refresh_tx = Some(tx);
        self.next_refresh = Some(now + RETRY_INTERVAL);
        let lifetime = DEFAULT_LIFETIME_SECS.to_be_bytes();
        let pkt = self.build_signed_request(REFRESH_REQUEST, tx, &[(ATTR_LIFETIME, &lifetime)]);
        self.pending_outbound.push(pkt);
    }

    fn build_signed_request(
        &self,
        msg_type: u16,
        tx: TransactionId,
        extra: &[(u16, &[u8])],
    ) -> Vec<u8> {
        let realm = self.realm.as_deref().unwrap_or("");
        let nonce = self.nonce.as_deref().unwrap_or("");
        let mut attrs: Vec<(u16, &[u8])> = Vec::with_capacity(extra.len() + 3);
        attrs.extend_from_slice(extra);
        attrs.push((ATTR_USERNAME, self.username.as_bytes()));
        attrs.push((ATTR_REALM, realm.as_bytes()));
        attrs.push((ATTR_NONCE, nonce.as_bytes()));

        let mut msg = build_message(msg_type, tx, &attrs);
        // RFC 5389 §15.4: length header includes MESSAGE-INTEGRITY (24 bytes) while hashing.
        let body_len = (msg.len() - 20 + 24) as u16;
        msg[2..4].copy_from_slice(&body_len.to_be_bytes());
        let key_input = format!("{}:{}:{}", self.username, realm, self.credential);
        let key = md5(key_input.as_bytes());
        let mac = hmac_sha1(&key, &msg);
        msg.extend_from_slice(&ATTR_MESSAGE_INTEGRITY.to_be_bytes());
        msg.extend_from_slice(&20u16.to_be_bytes());
        msg.extend_from_slice(&mac);
        msg
    }
}

fn build_send_indication(peer_id: u64, peer: SocketAddr, payload: &[u8]) -> Vec<u8> {
    let tx = stun::new_transaction_id(peer_id);
    let peer_attr = encode_xor_addr(peer, &tx);
    build_message(
        SEND_INDICATION,
        tx,
        &[(ATTR_XOR_PEER_ADDRESS, &peer_attr), (ATTR_DATA, payload)],
    )
}

fn build_message(msg_type: u16, tx: TransactionId, attrs: &[(u16, &[u8])]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&msg_type.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // length filled below
    out.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    out.extend_from_slice(&tx);
    for &(attr_type, val) in attrs {
        out.extend_from_slice(&attr_type.to_be_bytes());
        out.extend_from_slice(&(val.len() as u16).to_be_bytes());
        out.extend_from_slice(val);
        let pad = (4 - (val.len() % 4)) % 4;
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    let body_len = (out.len() - 20) as u16;
    out[2..4].copy_from_slice(&body_len.to_be_bytes());
    out
}

fn parse_attrs(body: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 4 <= body.len() {
        let attr_type = u16::from_be_bytes([body[pos], body[pos + 1]]);
        let attr_len = u16::from_be_bytes([body[pos + 2], body[pos + 3]]) as usize;
        let start = pos + 4;
        let Some(end) = start.checked_add(attr_len) else {
            break;
        };
        if end > body.len() {
            break;
        }
        out.push((attr_type, &body[start..end]));
        let padded = (attr_len + 3) & !3;
        let Some(next) = start.checked_add(padded) else {
            break;
        };
        pos = next;
    }
    out
}

fn parse_error_code(val: &[u8]) -> Option<u16> {
    if val.len() < 4 {
        return None;
    }
    let class = (val[2] & 0x07) as u16;
    let number = val[3] as u16;
    Some(class * 100 + number)
}

fn encode_xor_addr(addr: SocketAddr, tx: &TransactionId) -> Vec<u8> {
    let xport = addr.port() ^ ((MAGIC_COOKIE >> 16) as u16);
    match addr.ip() {
        IpAddr::V4(ip) => {
            let mut xip = ip.octets();
            for (b, c) in xip.iter_mut().zip(MAGIC_COOKIE.to_be_bytes()) {
                *b ^= c;
            }
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&[0x00, 0x01]);
            out.extend_from_slice(&xport.to_be_bytes());
            out.extend_from_slice(&xip);
            out
        }
        IpAddr::V6(ip) => {
            let mut xip = ip.octets();
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
            mask[4..16].copy_from_slice(tx);
            for (b, m) in xip.iter_mut().zip(mask) {
                *b ^= m;
            }
            let mut out = Vec::with_capacity(20);
            out.extend_from_slice(&[0x00, 0x02]);
            out.extend_from_slice(&xport.to_be_bytes());
            out.extend_from_slice(&xip);
            out
        }
    }
}

fn parse_xor_addr(val: &[u8], tx: &TransactionId) -> Option<SocketAddr> {
    if val.len() < 4 {
        return None;
    }
    let family = val[1];
    let port = u16::from_be_bytes([val[2], val[3]]) ^ ((MAGIC_COOKIE >> 16) as u16);
    match family {
        0x01 if val.len() >= 8 => {
            let mut ip = [val[4], val[5], val[6], val[7]];
            for (b, c) in ip.iter_mut().zip(MAGIC_COOKIE.to_be_bytes()) {
                *b ^= c;
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(ip)), port))
        }
        0x02 if val.len() >= 20 => {
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&val[4..20]);
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
            mask[4..16].copy_from_slice(tx);
            for (b, m) in ip.iter_mut().zip(mask) {
                *b ^= m;
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip)), port))
        }
        _ => None,
    }
}

// ---------- compact RFC 1321 MD5 & RFC 2104/3174 HMAC-SHA1 ----------
// Only used for STUN long-term credential MESSAGE-INTEGRITY (RFC 5389 §15.4).

fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let (mut h0, mut h1, mut h2, mut h3, mut h4): (u32, u32, u32, u32, u32) =
        (0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0);

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let h = sha1(key);
        k[..20].copy_from_slice(&h);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for b in k {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha1(&inner);

    let mut outer = Vec::with_capacity(64 + 20);
    for b in k {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    sha1(&outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn rfc_md5_and_hmac_sha1_vectors() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex(&hmac_sha1(
                b"key",
                b"The quick brown fox jumps over the lazy dog"
            )),
            "de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9"
        );
    }

    #[test]
    fn allocates_authenticates_and_relays_data() {
        let now = Instant::now();
        let server: SocketAddr = "127.0.0.1:3478".parse().unwrap();
        let relayed: SocketAddr = "203.0.113.9:55000".parse().unwrap();
        let peer: SocketAddr = "198.51.100.4:44000".parse().unwrap();

        let mut client = TurnClient::new(
            1,
            ResolvedTurn {
                addr: server,
                username: "u1".to_owned(),
                credential: "p1".to_owned(),
            },
            now,
        );

        // 1. Initial unauthenticated Allocate request.
        let out = client.poll(now);
        assert_eq!(out.len(), 1);
        assert_eq!(u16::from_be_bytes([out[0][0], out[0][1]]), ALLOCATE_REQUEST);
        let mut tx = [0u8; 12];
        tx.copy_from_slice(&out[0][8..20]);

        // 2. Server replies 401 Unauthorized with REALM + NONCE.
        let err_code = [0, 0, 4, 1, b'U', b'n', b'a', b'u'];
        let challenge = build_message(
            ALLOCATE_ERROR,
            tx,
            &[
                (ATTR_ERROR_CODE, &err_code),
                (ATTR_REALM, b"cpx.call"),
                (ATTR_NONCE, b"n-123"),
            ],
        );
        assert_eq!(
            client.handle_packet(server, &challenge, now),
            TurnEvent::Handled
        );

        // 3. Client sends authenticated Allocate with MESSAGE-INTEGRITY.
        let out = client.poll(now);
        assert_eq!(out.len(), 1);
        let auth_pkt = &out[0];
        let mut auth_tx = [0u8; 12];
        auth_tx.copy_from_slice(&auth_pkt[8..20]);
        let auth_attrs = parse_attrs(&auth_pkt[20..]);
        assert!(auth_attrs.iter().any(|(t, _)| *t == ATTR_MESSAGE_INTEGRITY));
        assert!(auth_attrs
            .iter()
            .any(|(t, v)| *t == ATTR_USERNAME && *v == b"u1"));

        // 4. Server replies Allocate Success with XOR-RELAYED-ADDRESS.
        let xrel = encode_xor_addr(relayed, &auth_tx);
        let lifetime = 600u32.to_be_bytes();
        let ok = build_message(
            ALLOCATE_SUCCESS,
            auth_tx,
            &[
                (ATTR_XOR_RELAYED_ADDRESS, &xrel),
                (ATTR_LIFETIME, &lifetime),
            ],
        );
        assert_eq!(
            client.handle_packet(server, &ok, now),
            TurnEvent::Allocated(relayed)
        );
        assert_eq!(client.relayed_addr(), Some(relayed));

        // 5. Wrapping outgoing media queues CreatePermission and returns Send Indication.
        let send_ind = client.wrap_send(peer, b"hello-rtp", now).unwrap();
        assert_eq!(
            u16::from_be_bytes([send_ind[0], send_ind[1]]),
            SEND_INDICATION
        );
        let ctrl = client.poll(now);
        assert_eq!(ctrl.len(), 1);
        assert_eq!(
            u16::from_be_bytes([ctrl[0][0], ctrl[0][1]]),
            CREATE_PERMISSION_REQUEST
        );

        // 6. Incoming Data Indication unwraps peer address + payload.
        let dtx = stun::new_transaction_id(99);
        let xpeer = encode_xor_addr(peer, &dtx);
        let data_ind = build_message(
            DATA_INDICATION,
            dtx,
            &[(ATTR_XOR_PEER_ADDRESS, &xpeer), (ATTR_DATA, b"from-peer")],
        );
        assert_eq!(
            client.handle_packet(server, &data_ind, now),
            TurnEvent::Data {
                peer,
                data: b"from-peer".to_vec(),
            }
        );
    }

    #[test]
    fn resolves_only_udp_turn_urls() {
        let ok = resolve_turn_server(&TurnServer {
            url: "turn:127.0.0.1:3478?transport=udp".to_owned(),
            username: "u".to_owned(),
            credential: "p".to_owned(),
        });
        assert!(ok.is_some());
        let tcp = resolve_turn_server(&TurnServer {
            url: "turn:127.0.0.1:3478?transport=tcp".to_owned(),
            username: "u".to_owned(),
            credential: "p".to_owned(),
        });
        assert!(tcp.is_none());
        let tls = resolve_turn_server(&TurnServer {
            url: "turns:127.0.0.1:443".to_owned(),
            username: "u".to_owned(),
            credential: "p".to_owned(),
        });
        assert!(tls.is_none());
    }
}
