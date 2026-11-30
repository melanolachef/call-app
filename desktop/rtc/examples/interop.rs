//! Browser interoperability driver for `cpx-rtc` (str0m + `{ native: ... }`).
//!
//! Connects to a real CPX Call server over WebSocket as a participant sharing
//! a pre-recorded Annex B H.264 stream (for instance from `examples/captura.rs`
//! or `ffmpeg`), offers `sendonly` H.264 via `{ native: ... }` to every peer
//! that clicks "Assistir", and logs connection state, keyframe requests and
//! TWCC bitrate estimates.
//!
//! Example:
//! ```sh
//! ffmpeg -f lavfi -i testsrc2=size=1280x720:rate=30 -t 4 \
//!   -c:v libx264 -profile:v baseline -level 3.1 -pix_fmt yuv420p \
//!   -g 30 -keyint_min 30 -bf 0 -tune zerolatency -x264-params repeat-headers=1 \
//!   -f h264 /tmp/test.h264
//! cargo run --manifest-path desktop/Cargo.toml -p cpx-rtc --example interop -- \
//!   ws://127.0.0.1:3001/ws/teste-nativo /tmp/test.h264
//! ```

use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpx_rtc::{Frame, ScreenSender, ShareConfig, SignalEvent, Str0mSender};
use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error as WsError, Message, WebSocket};

const FPS: u64 = 30;
const FRAME_INTERVAL: Duration = Duration::from_micros(1_000_000 / FPS);
const RTP_STEP_90KHZ: u64 = 90_000 / FPS;

struct EncodedAu {
    data: Arc<[u8]>,
    keyframe: bool,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let ws_url = args.next().unwrap_or_else(|| {
        eprintln!("Uso: interop <ws://host:porta/ws/sala> <arquivo.h264> [segundos]");
        std::process::exit(2);
    });
    let h264_path = args.next().unwrap_or_else(|| {
        eprintln!("Faltou o caminho do arquivo Annex B .h264");
        std::process::exit(2);
    });
    let max_secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(60);

    let raw = std::fs::read(&h264_path).expect("ler arquivo .h264");
    let frames = split_access_units(&raw);
    assert!(
        !frames.is_empty() && frames.iter().any(|f| f.keyframe),
        "o arquivo H.264 precisa ter pelo menos um quadro-chave (IDR)"
    );
    let first_idr = frames.iter().position(|f| f.keyframe).unwrap_or(0);
    println!(
        "carregados {} quadros H.264 ({} IDRs) de {h264_path}",
        frames.len(),
        frames.iter().filter(|f| f.keyframe).count()
    );

    let (mut ws, _) = tungstenite::connect(&ws_url).expect("conectar no WebSocket da sala");
    set_ws_nonblocking(&mut ws);

    let mut sender = Str0mSender::new(ShareConfig {
        stun_servers: Vec::new(), // LAN/localhost interop
        ..ShareConfig::default()
    });
    println!("conectado em {ws_url} (IP host: {})", sender.host_ip());

    let started = Instant::now();
    let deadline = started + Duration::from_secs(max_secs);
    let mut next_frame_at = started;
    let mut frame_idx = first_idr;
    let mut rtp_time = 0u64;
    let mut sent_frames = 0u64;
    let mut force_idr = false;

    while Instant::now() < deadline {
        // 1. Drain incoming WebSocket messages from the signaling server.
        loop {
            match ws.read() {
                Ok(Message::Text(text)) => {
                    if let Ok(msg) = serde_json::from_str::<Value>(&text) {
                        handle_ws(&mut ws, &mut sender, &msg);
                    }
                }
                Ok(Message::Ping(payload)) => {
                    let _ = ws.send(Message::Pong(payload));
                }
                Ok(Message::Close(_)) => {
                    println!("WebSocket fechado pelo servidor");
                    return;
                }
                Ok(_) => {}
                Err(WsError::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    break;
                }
                Err(e) => {
                    eprintln!("erro WebSocket: {e}");
                    return;
                }
            }
        }

        // 2. Push next H.264 frame at 30 FPS whenever anyone is watching.
        let now = Instant::now();
        if now >= next_frame_at {
            next_frame_at += FRAME_INTERVAL;
            if now > next_frame_at + Duration::from_millis(100) {
                next_frame_at = now + FRAME_INTERVAL;
            }
            if sender.connected_count() > 0 {
                if force_idr {
                    frame_idx = first_idr;
                    force_idr = false;
                }
                let au = &frames[frame_idx];
                sender.push_frame(&Frame {
                    data: au.data.clone(),
                    keyframe: au.keyframe,
                    captured: now,
                    rtp_time_90khz: rtp_time,
                });
                sent_frames += 1;
                frame_idx = (frame_idx + 1) % frames.len();
            }
            rtp_time += RTP_STEP_90KHZ;
        }

        // 3. Drive str0m (UDP packets, timers, BWE, keyframe coalescer).
        let (events, next_wake) = sender.poll(Instant::now());
        for ev in events {
            match ev {
                SignalEvent::Offer { peer_id, sdp } => {
                    println!("-> enviando oferta nativa H.264 para peer {peer_id}");
                    send_signal(
                        &mut ws,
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
                    send_signal(
                        &mut ws,
                        peer_id,
                        json!({
                            "native": {
                                "candidate": {
                                    "candidate": candidate,
                                    "sdpMid": sdp_mid,
                                    "sdpMLineIndex": sdp_mline_index,
                                }
                            }
                        }),
                    );
                }
                SignalEvent::Connected { peer_id } => {
                    println!("== peer {peer_id} conectado via str0m!");
                }
                SignalEvent::Disconnected { peer_id } => {
                    println!("== peer {peer_id} desconectou");
                }
                SignalEvent::Unsupported { peer_id } => {
                    println!("!! peer {peer_id} recusou H.264 (precisaria fallback WebView)");
                    send_signal(&mut ws, peer_id, json!({ "native": { "stop": true } }));
                }
                SignalEvent::RequestKeyframe => {
                    force_idr = true;
                }
                SignalEvent::TargetBitrate(bps) => {
                    println!("~ BWE alvo: {} kb/s", bps / 1000);
                }
            }
        }

        let sleep_until = next_wake.min(next_frame_at);
        let wait = sleep_until
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(5));
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    println!("encerrado após {max_secs}s ({sent_frames} quadros enviados)");
}

fn handle_ws(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, sender: &mut Str0mSender, msg: &Value) {
    match msg.get("type").and_then(Value::as_str) {
        Some("welcome") => {
            let my_id = msg.get("id").and_then(Value::as_u64).unwrap_or(0);
            println!("welcome: meu id = {my_id}");
            if let Some(peers) = msg.get("peers").and_then(Value::as_array) {
                for id in peers.iter().filter_map(Value::as_u64) {
                    announce_to(ws, id);
                }
            }
        }
        Some("peer-joined") => {
            if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                println!("peer {id} entrou na sala");
                announce_to(ws, id);
            }
        }
        Some("peer-left") => {
            if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                sender.remove_viewer(id);
            }
        }
        Some("signal") => {
            let Some(from) = msg.get("from").and_then(Value::as_u64) else {
                return;
            };
            let Some(data) = msg.get("data").and_then(Value::as_object) else {
                return;
            };
            if let Some(watch) = data.get("watch").and_then(Value::as_bool) {
                if watch {
                    println!("<- peer {from} clicou em Assistir");
                    if let Err(e) = sender.add_viewer(from, Instant::now()) {
                        eprintln!("erro ao criar viewer {from}: {e}");
                    }
                } else {
                    println!("<- peer {from} parou de assistir");
                    sender.remove_viewer(from);
                    send_signal(ws, from, json!({ "native": { "stop": true } }));
                }
            } else if let Some(native) = data.get("native").and_then(Value::as_object) {
                if let Some(desc) = native.get("description").and_then(Value::as_object) {
                    if desc.get("type").and_then(Value::as_str) == Some("answer") {
                        if let Some(sdp) = desc.get("sdp").and_then(Value::as_str) {
                            println!("<- resposta SDP recebida de peer {from}");
                            if let Err(e) = sender.accept_answer(from, sdp) {
                                eprintln!("erro ao aceitar resposta de {from}: {e}");
                            }
                        }
                    }
                } else if let Some(cand) = native.get("candidate").and_then(Value::as_object) {
                    if let Some(line) = cand.get("candidate").and_then(Value::as_str) {
                        sender.add_remote_candidate(from, line);
                    }
                }
            }
        }
        _ => {}
    }
}

fn announce_to(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, peer_id: u64) {
    send_signal(
        ws,
        peer_id,
        json!({ "nick": "Nativo (str0m)", "photo": "", "hwH264": true, "banner": "" }),
    );
    send_signal(
        ws,
        peer_id,
        json!({ "sharing": true, "audio": false, "mode": "jogo", "height": 720, "fps": 30 }),
    );
}

fn send_signal(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, to: u64, data: Value) {
    let text = json!({ "to": to, "data": data }).to_string();
    let _ = ws.send(Message::Text(text.into()));
}

fn set_ws_nonblocking(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>) {
    if let MaybeTlsStream::Plain(tcp) = ws.get_mut() {
        let _ = tcp.set_nonblocking(true);
    }
}

/// Splits an Annex B `.h264` byte stream into per-picture access units,
/// attaching SPS/PPS/SEI to the following IDR/P slice and dropping filler/AUD.
fn split_access_units(data: &[u8]) -> Vec<EncodedAu> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let code = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((code, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }

    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut has_vcl = false;
    let mut is_idr = false;

    for (n, &(_, payload)) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(data.len(), |&(code, _)| code);
        if end <= payload {
            continue;
        }
        let unit = &data[payload..end];
        let nalu_type = unit[0] & 0x1F;
        // Drop AUD (9) and filler (12).
        if matches!(nalu_type, 9 | 12) {
            continue;
        }
        // A VCL slice with first_mb_in_slice == 0 (Exp-Golomb bit 7 = 1) or
        // any non-VCL header (SPS/PPS/SEI) after a VCL slice begins a new picture.
        let starts_new = match nalu_type {
            6..=8 => true,
            1 | 5 => unit.get(1).is_some_and(|b| b & 0x80 != 0),
            _ => false,
        };
        if has_vcl && starts_new {
            out.push(EncodedAu {
                data: Arc::from(cur.as_slice()),
                keyframe: is_idr,
            });
            cur.clear();
            has_vcl = false;
            is_idr = false;
        }
        cur.extend_from_slice(&[0, 0, 0, 1]);
        cur.extend_from_slice(unit);
        if nalu_type == 5 {
            has_vcl = true;
            is_idr = true;
        } else if nalu_type == 1 {
            has_vcl = true;
        }
    }
    if has_vcl {
        out.push(EncodedAu {
            data: Arc::from(cur.as_slice()),
            keyframe: is_idr,
        });
    }
    out
}
