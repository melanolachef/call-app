//! Native screen sharing, phase 1 (docs/nativo/README.md): capture and encode
//! on the GPU, outside the WebView. A `Sharer` runs on its own thread and hands
//! out H.264 access units (Annex B, no filler) through a callback; `cpx_rtc`
//! (`ShareSession` / `Str0mSender`) sends them to viewers over WebRTC, and
//! `crate::native_share` wires both to Tauri commands.

pub mod audio;
pub mod h264;
pub mod sources;

#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod sharer;
#[cfg(windows)]
#[allow(unused_imports)] // examples/captura.rs doesn't use SharerControl
pub use sharer::{Sharer, SharerControl};

use std::sync::Arc;
use std::time::{Duration, Instant};

#[allow(unused_imports)] // re-exported for callers; examples/captura.rs doesn't use cpx_rtc
pub use cpx_rtc::{
    Frame, FramePusher, ScreenSender, ShareConfig, ShareSession, SignalEvent, Str0mSender,
};

/// Which display surface the GPU capturer targets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureTarget {
    #[default]
    PrimaryMonitor,
    Monitor(usize),
    Window(usize),
}

impl CaptureTarget {
    /// Parses a source id produced by `sources::list_sources` (`"window:<hwnd>"`
    /// or `"monitor:<hmonitor>"`). Unknown or missing ids fall back to the
    /// primary monitor.
    pub fn parse(source_id: Option<&str>) -> Self {
        let Some(raw) = source_id.map(str::trim) else {
            return Self::PrimaryMonitor;
        };
        if let Some(hwnd) = raw
            .strip_prefix("window:")
            .and_then(|rest| rest.parse::<usize>().ok())
            .filter(|&n| n != 0)
        {
            return Self::Window(hwnd);
        }
        if let Some(hmonitor) = raw
            .strip_prefix("monitor:")
            .and_then(|rest| rest.parse::<usize>().ok())
            .filter(|&n| n != 0)
        {
            return Self::Monitor(hmonitor);
        }
        Self::PrimaryMonitor
    }
}

/// What to encode. The screen or window is scaled to `width`×`height`; when
/// `width` is 0, `Sharer` fits the target's aspect ratio to `height` without
/// upscaling.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Target bitrate in bits per second; changeable live (`set_bitrate`).
    pub bitrate: u32,
    pub target: CaptureTarget,
}

/// One encoded frame, ready for RTP packetization.
#[derive(Debug)]
pub struct AccessUnit {
    /// Annex B, filler data and delimiters removed (h264::clean_access_unit).
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Capture time, in 90 kHz RTP clock units since the share started.
    pub rtp_time: u64,
    /// From handing the frame to the encoder until it came out.
    pub encode_latency: Duration,
}

impl AccessUnit {
    /// Converts this encoded unit into a `cpx_rtc::Frame` ready to fan out
    /// to every viewer over `str0m`.
    pub fn into_frame(self, captured: Instant) -> Frame {
        Frame {
            data: Arc::from(self.data),
            keyframe: self.keyframe,
            captured,
            rtp_time_90khz: self.rtp_time,
        }
    }
}

/// Counters for the capture example and, later, the page's quality label.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub encoder: String,
    pub rate_control: String,
    pub captured: u64,
    /// Captured while the encoder was still busy (the newest frame wins).
    pub dropped: u64,
    /// The screen didn't change: the last frame was sent again.
    pub repeated: u64,
    pub encoded: u64,
    pub keyframes: u64,
    pub bytes: u64,
    /// Bytes of filler data the encoder produced and we dropped.
    pub filler_bytes: u64,
}

/// Viewers ask for keyframes when they lose packets (PLI/FIR); one IDR per
/// this long serves them all (docs/nativo/02-webrtc.md).
pub const KEYFRAME_MIN_GAP: Duration = Duration::from_millis(500);

/// 100 ns units (Media Foundation) → 90 kHz (RTP video clock).
pub fn rtp_time(time_100ns: i64) -> u64 {
    (time_100ns.max(0) as u64) * 9 / 1000
}

/// Fits a captured monitor (`src_w` × `src_h`) to `target_h` while keeping the
/// monitor's aspect ratio, never upscaling past native height, and rounding
/// both dimensions to even numbers (required by NV12 / H.264).
pub fn fit_dimensions(src_w: u32, src_h: u32, target_h: u32) -> (u32, u32) {
    if src_w < 2 || src_h < 2 {
        return (1280, 720);
    }
    let out_h = (target_h.clamp(240, 2160).min(src_h) / 2 * 2).max(2);
    let scaled_w = ((src_w as u64 * out_h as u64 + (src_h as u64 / 2)) / src_h as u64) as u32;
    let out_w = (scaled_w.clamp(2, 3840) / 2 * 2).max(2);
    (out_w, out_h)
}

#[cfg(test)]
mod tests {
    use super::{fit_dimensions, rtp_time, CaptureTarget};

    #[test]
    fn converts_media_foundation_time_to_rtp_clock() {
        assert_eq!(rtp_time(10_000_000), 90_000); // 1 s
        assert_eq!(rtp_time(333_333), 2_999); // one frame at 30 fps
        assert_eq!(rtp_time(-5), 0);
    }

    #[test]
    fn fits_monitor_dimensions_with_even_aspect_ratio() {
        assert_eq!(fit_dimensions(1920, 1080, 720), (1280, 720));
        assert_eq!(fit_dimensions(1920, 1080, 480), (852, 480));
        // Never upscales past native monitor height.
        assert_eq!(fit_dimensions(1920, 1080, 1440), (1920, 1080));
        // Preserves ultrawide 21:9 ratio with even width.
        assert_eq!(fit_dimensions(2560, 1080, 720), (1706, 720));
    }

    #[test]
    fn parses_capture_target_ids() {
        assert_eq!(CaptureTarget::parse(None), CaptureTarget::PrimaryMonitor);
        assert_eq!(
            CaptureTarget::parse(Some("")),
            CaptureTarget::PrimaryMonitor
        );
        assert_eq!(
            CaptureTarget::parse(Some("window:0")),
            CaptureTarget::PrimaryMonitor
        );
        assert_eq!(
            CaptureTarget::parse(Some("window:123456")),
            CaptureTarget::Window(123456)
        );
        assert_eq!(
            CaptureTarget::parse(Some("monitor:65537")),
            CaptureTarget::Monitor(65537)
        );
        assert_eq!(
            CaptureTarget::parse(Some("bogus:42")),
            CaptureTarget::PrimaryMonitor
        );
    }
}
