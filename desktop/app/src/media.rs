//! Image decoding, URL extraction, and chat timestamp formatting helpers for `cpx-app`.

use std::time::{SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;

/// Decoded RGBA8 image ready to be converted into `slint::Image` on the UI thread.
#[derive(Clone)]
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
    }
}
