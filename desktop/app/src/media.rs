//! Image decoding, URL extraction, and chat timestamp formatting helpers for `cpx-app`.

use std::time::{SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;

/// Decoded RGBA8 image ready to be converted into `slint::Image` on the UI thread.
#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes PNG, JPEG, WebP or GIF bytes into RGBA8, scaling down to fit inside
/// `max_dim` on the longest side while keeping aspect ratio.
pub fn decode_image_bytes(bytes: &[u8], max_dim: u32) -> Option<DecodedImage> {
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let resized = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (rw, rh) = rgba.dimensions();
    Some(DecodedImage {
        width: rw,
        height: rh,
        rgba: rgba.into_raw(),
    })
}

/// Encodes any PNG/JPEG/WebP/GIF image into a compact square-cropped JPEG
/// `data:image/jpeg;base64,...` URI suitable for profile avatars and group icons
/// (guaranteed under 32 KB so it fits both room profiles and `/api/grupos/{id}/icone`).
pub fn encode_avatar_data_url(bytes: &[u8], size: u32) -> Result<String, String> {
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("imagem inválida ou grande demais (máx. 8 MB)".to_owned());
    }
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("não foi possível ler a imagem: {e}"))?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h).max(1);
    let cropped = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let resized = cropped
        .resize_exact(size, size, FilterType::Triangle)
        .to_rgb8();

    for quality in [82u8, 68, 54, 40] {
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        if enc
            .encode(resized.as_raw(), size, size, image::ExtendedColorType::Rgb8)
            .is_ok()
            && out.len() <= 32 * 1024
        {
            return Ok(format!("data:image/jpeg;base64,{}", base64_encode(&out)));
        }
    }
    Err("imagem grande demais mesmo após compressão".to_owned())
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() {
            input[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < input.len() {
            input[i + 2] as u32
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 63) as usize] as char);
        out.push(TABLE[((triple >> 12) & 63) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((triple >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(triple & 63) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

/// Decodes a `data:image/...;base64,...` URI (used for group icons and peer avatars).
pub fn decode_data_url_image(data_url: &str, max_dim: u32) -> Option<DecodedImage> {
    let rest = data_url.trim().strip_prefix("data:image/")?;
    let (_, b64) = rest.split_once(";base64,")?;
    let raw = decode_base64(b64)?;
    decode_image_bytes(&raw, max_dim)
}

/// Pure-Rust standard Base64 decoder (ignores ASCII whitespace).
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut acc: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Ensures an image fits inside the CPX Call server's 512 KB upload limit,
/// resizing and re-encoding as JPEG when larger than 480 KB.
pub fn prepare_image_for_upload(bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    const MAX_BYTES: usize = 480 * 1024;
    if bytes.is_empty() {
        return None;
    }
    let fmt = image::guess_format(bytes).ok()?;
    let mime = match fmt {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        image::ImageFormat::Gif => "image/gif",
        image::ImageFormat::WebP => "image/webp",
        _ => "image/jpeg",
    };
    if bytes.len() <= MAX_BYTES
        && matches!(
            fmt,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
        )
    {
        return Some((bytes.to_vec(), mime));
    }
    let img = image::load_from_memory(bytes).ok()?;
    for max_dim in [1280u32, 960, 720, 540] {
        let scaled = if img.width() > max_dim || img.height() > max_dim {
            img.resize(max_dim, max_dim, FilterType::Triangle)
        } else {
            img.clone()
        };
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
        if enc.encode_image(&scaled.to_rgb8()).is_ok() && out.len() <= MAX_BYTES {
            return Some((out, "image/jpeg"));
        }
    }
    None
}

/// Synthesizes a fun 48 kHz mono soundpad clip for the room call.
pub fn synth_soundpad_clip(id: &str) -> Vec<f32> {
    const SR: f32 = 48_000.0;
    let push_note = |buf: &mut Vec<f32>, freq: f32, ms: u32, amp: f32, harmonics: bool| {
        let n = ((SR * ms as f32) / 1000.0) as usize;
        for i in 0..n {
            let t = i as f32 / SR;
            let env = if i < 240 {
                i as f32 / 240.0
            } else if i + 720 > n {
                (n - i) as f32 / 720.0
            } else {
                1.0
            };
            let phase = 2.0 * std::f32::consts::PI * freq * t;
            let s = if harmonics {
                (phase.sin() * 0.65 + (2.0 * phase).sin() * 0.25 + (3.0 * phase).sin() * 0.10)
                    * amp
                    * env
            } else {
                phase.sin() * amp * env
            };
            buf.push(s);
        }
    };

    let mut out = Vec::with_capacity(48_000);
    match id {
        "buzina" => {
            // Classic airhorn triple blast
            for &(ms, gap) in &[(130u32, 45u32), (130, 45), (360, 0)] {
                let n = ((SR * ms as f32) / 1000.0) as usize;
                for i in 0..n {
                    let t = i as f32 / SR;
                    let env = if i < 200 {
                        i as f32 / 200.0
                    } else if i + 600 > n {
                        (n - i) as f32 / 600.0
                    } else {
                        1.0
                    };
                    let f1 = 440.0;
                    let f2 = 554.37;
                    let f3 = 659.25;
                    let w = (2.0 * std::f32::consts::PI * f1 * t).sin() * 0.35
                        + (2.0 * std::f32::consts::PI * f2 * t).sin() * 0.35
                        + (2.0 * std::f32::consts::PI * f3 * t).sin() * 0.30;
                    out.push((w * 1.4).tanh() * 0.32 * env);
                }
                out.resize(out.len() + ((SR * gap as f32) / 1000.0) as usize, 0.0);
            }
        }
        "vitoria" => {
            // Upbeat victory fanfare (C5 - E5 - G5 - C6)
            push_note(&mut out, 523.25, 110, 0.28, true);
            push_note(&mut out, 659.25, 110, 0.28, true);
            push_note(&mut out, 783.99, 110, 0.28, true);
            push_note(&mut out, 1046.50, 320, 0.32, true);
        }
        "derrota" => {
            // Sad trombone descending (D4 -> Db4 -> C4 -> B3)
            push_note(&mut out, 293.66, 220, 0.28, true);
            push_note(&mut out, 277.18, 220, 0.28, true);
            push_note(&mut out, 261.63, 220, 0.28, true);
            push_note(&mut out, 246.94, 420, 0.30, true);
        }
        "moeda" => {
            // Retro coin pickup (B5 -> E6)
            push_note(&mut out, 987.77, 85, 0.26, false);
            push_note(&mut out, 1318.51, 260, 0.28, false);
        }
        "alarme" => {
            // Double alert chirp
            for _ in 0..3 {
                push_note(&mut out, 880.0, 95, 0.28, false);
                push_note(&mut out, 1174.66, 95, 0.28, false);
            }
        }
        _ => {
            // Friendly ping / applause shimmer
            push_note(&mut out, 587.33, 90, 0.25, true);
            push_note(&mut out, 880.0, 200, 0.28, true);
        }
    }
    out
}

/// Extracts the first `http://` or `https://` URL found inside a chat message.
pub fn extract_first_url(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let cleaned = token
            .trim_start_matches(['(', '[', '<', '"', '\''])
            .trim_end_matches([')', ']', '>', '"', '\'', ',', '.', ';', '!', '?']);
        if cleaned.starts_with("https://") || cleaned.starts_with("http://") {
            let after_scheme = cleaned.split_once("://").map(|(_, r)| r).unwrap_or("");
            if after_scheme.contains('.') || after_scheme.starts_with("localhost") {
                return Some(cleaned.to_owned());
            }
        }
    }
    None
}

/// Normalizes a Unix timestamp (seconds or milliseconds) to seconds.
pub fn normalize_unix_secs(ts: i64) -> i64 {
    if ts > 10_000_000_000 {
        ts / 1000
    } else {
        ts
    }
}

/// Local timezone offset in seconds (best-effort; defaults to UTC-3 Brasilia if unavailable).
fn local_offset_secs() -> i64 {
    // Keep zero external crates: Brazil (UTC-3) is the primary user base; respect
    // `CPX_TZ_OFFSET_HOURS` if explicitly overridden.
    if let Ok(v) = std::env::var("CPX_TZ_OFFSET_HOURS") {
        if let Ok(h) = v.trim().parse::<i64>() {
            return h.clamp(-12, 14) * 3600;
        }
    }
    -3 * 3600
}

/// Formats a Unix timestamp as `HH:MM` (24-hour clock).
pub fn format_time_hhmm(ts: i64) -> String {
    let secs = normalize_unix_secs(ts);
    if secs <= 0 {
        return String::new();
    }
    let local = secs + local_offset_secs();
    let day_secs = local.rem_euclid(86_400);
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    format!("{h:02}:{m:02}")
}

/// Returns an integer day number (local calendar day) for grouping messages by day.
pub fn local_day_number(ts: i64) -> i64 {
    let secs = normalize_unix_secs(ts);
    if secs <= 0 {
        return 0;
    }
    (secs + local_offset_secs()).div_euclid(86_400)
}

/// Formats a local calendar day number as `"Hoje"`, `"Ontem"`, or `"DD/MM"`.
pub fn format_day_label(ts: i64) -> String {
    let day = local_day_number(ts);
    if day <= 0 {
        return String::new();
    }
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let today = local_day_number(now_secs);
    if day == today {
        return "Hoje".to_owned();
    }
    if day == today - 1 {
        return "Ontem".to_owned();
    }
    let (_y, m, d) = civil_from_days(day);
    format!("{d:02}/{m:02}")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01 -> (year, month, day)).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_urls_and_trims_punctuation() {
        assert_eq!(
            extract_first_url("olha isso https://www.hakaianimes.com/!"),
            Some("https://www.hakaianimes.com/".to_owned())
        );
        assert_eq!(
            extract_first_url("(https://open.spotify.com/track/33MHXe3XmCiqJRgXOOvua2)."),
            Some("https://open.spotify.com/track/33MHXe3XmCiqJRgXOOvua2".to_owned())
        );
        assert_eq!(extract_first_url("sem link aqui"), None);
    }

    #[test]
    fn formats_timestamps_and_calendar_days() {
        // 2026-12-09 12:00:00 UTC -> 09:00 UTC-3
        let ts = 1_796_817_600_i64;
        assert_eq!(format_time_hhmm(ts), "09:00");
        assert_eq!(format_time_hhmm(ts * 1000), "09:00");
        let (y, m, d) = civil_from_days(local_day_number(ts));
        assert_eq!((y, m, d), (2026, 12, 9));
    }

    #[test]
    fn decodes_minimal_png_image() {
        // Create a 4x2 RGBA PNG in memory using the `image` crate itself.
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        let decoded = decode_image_bytes(&buf, 320).expect("valid png");
        assert_eq!((decoded.width, decoded.height), (4, 2));
        assert_eq!(decoded.rgba.len(), 4 * 2 * 4);

        let (upload_bytes, mime) = prepare_image_for_upload(&buf).expect("upload ready");
        assert_eq!(mime, "image/png");
        assert_eq!(upload_bytes, buf);
    }

    #[test]
    fn decodes_data_url_and_synthesizes_soundpad_clips() {
        // 1x1 transparent PNG in base64
        let uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = decode_data_url_image(uri, 64).expect("valid data uri");
        assert_eq!((img.width, img.height), (1, 1));

        for id in ["buzina", "vitoria", "derrota", "moeda", "alarme", "ping"] {
            let clip = synth_soundpad_clip(id);
            assert!(clip.len() > 8000, "clip {id} should have audio samples");
        }
    }
}
