//! Native screen sharing, step 1 of phase 1 (docs/nativo/README.md): capture
//! and encode on the GPU, outside the WebView. A `Sharer` runs on its own
//! thread and hands out H.264 access units (Annex B, no filler) through a
//! callback; the WebRTC side (str0m, next step) sends them to the viewers.
//! Not wired into the app yet: `examples/captura.rs` drives it.

pub mod h264;

#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod sharer;
#[cfg(windows)]
#[allow(unused_imports)] // the app doesn't start a share yet; the example does
pub use sharer::Sharer;

use std::sync::Arc;
use std::time::{Duration, Instant};

#[allow(unused_imports)] // wired into the app in the next step
pub use cpx_rtc::{Frame, ScreenSender, ShareConfig, SignalEvent, Str0mSender};

/// What to encode. The screen is scaled to `width`×`height`.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Target bitrate in bits per second; changeable live (`set_bitrate`).
    pub bitrate: u32,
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

#[cfg(test)]
mod tests {
    use super::rtp_time;

    #[test]
    fn converts_media_foundation_time_to_rtp_clock() {
        assert_eq!(rtp_time(10_000_000), 90_000); // 1 s
        assert_eq!(rtp_time(333_333), 2_999); // one frame at 30 fps
        assert_eq!(rtp_time(-5), 0);
    }
}
