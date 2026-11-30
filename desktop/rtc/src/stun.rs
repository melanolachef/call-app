//! Minimal RFC 5389 STUN Binding Request/Response handling and host IP
//! discovery. str0m intentionally does not gather ICE candidates, so each
//! viewer socket discovers its own host address (route probe, zero packets)
//! and optional server-reflexive address from the room's STUN servers.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};

const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const MAGIC_COOKIE: u32 = 0x2112_A442;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

static NEXT_TX: AtomicU64 = AtomicU64::new(1);

/// 12-byte RFC 5389 STUN transaction ID.
pub type TransactionId = [u8; 12];

/// Generates a unique 12-byte transaction ID without needing a PRNG crate.
pub fn new_transaction_id(peer_id: u64) -> TransactionId {
    let seq = NEXT_TX.fetch_add(1, Ordering::Relaxed);
    let mut id = [0u8; 12];
    id[..4].copy_from_slice(&(peer_id as u32).to_be_bytes());
    id[4..12].copy_from_slice(&seq.to_be_bytes());
    id
}

/// Builds a 20-byte RFC 5389 STUN Binding Request.
pub fn binding_request(tx_id: TransactionId) -> [u8; 20] {
    let mut buf = [0u8; 20];
    buf[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    // Message length = 0 (no attributes).
    buf[4..8].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
    buf[8..20].copy_from_slice(&tx_id);
    buf
}

/// Parses a STUN Binding Success Response matching `expected_tx`, returning
/// the mapped public `SocketAddr` (preferring XOR-MAPPED-ADDRESS over
/// MAPPED-ADDRESS). Returns `None` for non-STUN packets or other transactions.
pub fn parse_binding_response(packet: &[u8], expected_tx: &TransactionId) -> Option<SocketAddr> {
    if packet.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([packet[0], packet[1]]);
    if msg_type != BINDING_SUCCESS {
        return None;
    }
    let msg_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    let cookie = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
    if cookie != MAGIC_COOKIE || &packet[8..20] != expected_tx {
        return None;
    }
    let end = 20usize.checked_add(msg_len)?;
    if end > packet.len() {
        return None;
    }

    let mut mapped = None;
    let mut pos = 20;
    while pos + 4 <= end {
        let attr_type = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
        let attr_len = u16::from_be_bytes([packet[pos + 2], packet[pos + 3]]) as usize;
        let val_start = pos + 4;
        let val_end = val_start.checked_add(attr_len)?;
        if val_end > end {
            break;
        }
        let val = &packet[val_start..val_end];
        match attr_type {
            ATTR_XOR_MAPPED_ADDRESS => {
                if let Some(addr) = parse_addr(val, Some(expected_tx)) {
                    return Some(addr);
                }
            }
            ATTR_MAPPED_ADDRESS if mapped.is_none() => {
                mapped = parse_addr(val, None);
            }
            _ => {}
        }
        // STUN attributes are padded to 4-byte boundaries.
        let padded = (attr_len + 3) & !3;
        pos = val_start.checked_add(padded)?;
    }
    mapped
}

fn parse_addr(val: &[u8], xor_tx: Option<&TransactionId>) -> Option<SocketAddr> {
    if val.len() < 4 {
        return None;
    }
    let family = val[1];
    let raw_port = u16::from_be_bytes([val[2], val[3]]);
    let port = match xor_tx {
        Some(_) => raw_port ^ ((MAGIC_COOKIE >> 16) as u16),
        None => raw_port,
    };
    match family {
        0x01 if val.len() >= 8 => {
            let mut octets = [val[4], val[5], val[6], val[7]];
            if xor_tx.is_some() {
                let cookie = MAGIC_COOKIE.to_be_bytes();
                for (b, c) in octets.iter_mut().zip(cookie) {
                    *b ^= c;
                }
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), port))
        }
        0x02 if val.len() >= 20 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&val[4..20]);
            if let Some(tx) = xor_tx {
                let mut mask = [0u8; 16];
                mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
                mask[4..16].copy_from_slice(tx);
                for (b, m) in octets.iter_mut().zip(mask) {
                    *b ^= m;
                }
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

/// Parses a STUN URL (`stun:host[:port]` or `host:port`) and resolves its
/// IPv4 socket address. Non-STUN URLs (like `turn:...`) return `None`.
pub fn resolve_stun_server(url: &str) -> Option<SocketAddr> {
    let trimmed = url.trim();
    let host_port = if let Some(rest) = trimmed.strip_prefix("stun:") {
        rest
    } else if trimmed.contains("://")
        || trimmed.starts_with("turn:")
        || trimmed.starts_with("turns:")
    {
        return None;
    } else {
        trimmed
    };
    // Strip query parameters if any (e.g. `?transport=udp`).
    let host_port = host_port.split('?').next().unwrap_or(host_port);
    let with_port = if host_port.contains(':') {
        host_port.to_owned()
    } else {
        format!("{host_port}:3478")
    };
    with_port
        .to_socket_addrs()
        .ok()?
        .find(|addr| addr.is_ipv4())
}

/// Discovers the machine's primary non-loopback IPv4 address using a UDP route
/// probe (no packets are sent). Falls back to `127.0.0.1` when offline.
///
/// Firefox refuses `127.0.0.1` WebRTC candidates, so using the LAN IP keeps
/// both local and LAN browsers happy.
pub fn discover_host_ipv4() -> Ipv4Addr {
    if let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        // RFC 5737 TEST-NET-1 / public DNS: UDP connect() only runs a route lookup.
        for target in ["8.8.8.8:80", "1.1.1.1:80", "192.0.2.1:80"] {
            if sock.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(local)) = sock.local_addr() {
                    let ip = *local.ip();
                    if !ip.is_unspecified() && !ip.is_loopback() {
                        return ip;
                    }
                }
            }
        }
    }
    Ipv4Addr::LOCALHOST
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_rfc5389_binding_request() {
        let tx = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = binding_request(tx);
        assert_eq!(req.len(), 20);
        assert_eq!(&req[0..4], &[0x00, 0x01, 0x00, 0x00]);
        assert_eq!(&req[4..8], &[0x21, 0x12, 0xA4, 0x42]);
        assert_eq!(&req[8..20], &tx);
    }

    #[test]
    fn parses_xor_mapped_ipv4_response() {
        let tx = [0xAA; 12];
        let ip = Ipv4Addr::new(203, 0, 113, 42);
        let port: u16 = 51234;
        let xport = port ^ ((MAGIC_COOKIE >> 16) as u16);
        let mut xip = ip.octets();
        for (b, c) in xip.iter_mut().zip(MAGIC_COOKIE.to_be_bytes()) {
            *b ^= c;
        }

        let mut pkt = Vec::new();
        pkt.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
        pkt.extend_from_slice(&12u16.to_be_bytes()); // attr header (4) + value (8)
        pkt.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(&tx);
        pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x01]); // reserved + IPv4
        pkt.extend_from_slice(&xport.to_be_bytes());
        pkt.extend_from_slice(&xip);

        assert_eq!(
            parse_binding_response(&pkt, &tx),
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        );
        // Wrong transaction ID must be ignored.
        assert_eq!(parse_binding_response(&pkt, &[0xBB; 12]), None);
    }

    #[test]
    fn parses_plain_mapped_address_when_xor_absent() {
        let tx = [0x11; 12];
        let ip = Ipv4Addr::new(198, 51, 100, 7);
        let port: u16 = 40000;

        let mut pkt = Vec::new();
        pkt.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
        pkt.extend_from_slice(&12u16.to_be_bytes());
        pkt.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(&tx);
        pkt.extend_from_slice(&ATTR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.extend_from_slice(&[0x00, 0x01]);
        pkt.extend_from_slice(&port.to_be_bytes());
        pkt.extend_from_slice(&ip.octets());

        assert_eq!(
            parse_binding_response(&pkt, &tx),
            Some(SocketAddr::new(IpAddr::V4(ip), port))
        );
    }

    #[test]
    fn ignores_non_stun_and_turn_urls() {
        assert_eq!(
            parse_binding_response(&[0x80, 0x60, 0x00, 0x01], &[0; 12]),
            None
        );
        assert_eq!(resolve_stun_server("turn:example.com:3478"), None);
        assert_eq!(resolve_stun_server("turns:example.com:443"), None);
        assert_eq!(
            resolve_stun_server("stun:127.0.0.1:19302"),
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 19302))
        );
    }
}
