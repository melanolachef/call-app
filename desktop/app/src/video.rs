//! H.264 decoding and portable encoding (`openh264`) for the native Slint app.
//!
//! Decodes incoming Annex B H.264 access units (from Windows GPU sharers,
//! browsers using H.264, or `examples/interop`) into RGB24 buffers ready for
//! `slint::SharedPixelBuffer<slint::Rgb8Pixel>`.

use openh264::decoder::Decoder;
use openh264::encoder::{Encoder, EncoderConfig};
use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};
use openh264::nal_units;

/// Decoded RGB24 frame ready to display in Slint.
pub struct RgbFrame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Stateful H.264 decoder for one watched remote screen.
pub struct VideoDecoder {
    inner: Decoder,
    rgb_buf: Vec<u8>,
}

impl VideoDecoder {
    pub fn new() -> Result<Self, String> {
        let inner = Decoder::new().map_err(|e| format!("openh264 decoder: {e}"))?;
        Ok(Self {
            inner,
            rgb_buf: Vec::new(),
        })
    }

    /// Feeds one Annex B H.264 access unit and returns the decoded RGB24 frame
    /// when a complete picture is produced.
    pub fn decode(&mut self, annex_b: &[u8]) -> Option<RgbFrame> {
        let mut last_dims: Option<(u32, u32)> = None;
        for nal in nal_units(annex_b) {
            if let Ok(Some(yuv)) = self.inner.decode(nal) {
                let (w, h) = yuv.dimensions();
                let needed = yuv.rgb8_len();
                self.rgb_buf.resize(needed, 0);
                yuv.write_rgb8(&mut self.rgb_buf);
                last_dims = Some((w as u32, h as u32));
            }
        }
        last_dims.map(|(width, height)| RgbFrame {
            width,
            height,
            rgb: self.rgb_buf.clone(),
        })
    }
}

/// Portable software H.264 encoder for cross-platform sharing / testing when
/// hardware capture isn't active.
pub struct PortableH264Encoder {
    inner: Encoder,
    width: usize,
    height: usize,
}

impl PortableH264Encoder {
    pub fn new(width: usize, height: usize, bitrate_bps: u32, fps: f32) -> Result<Self, String> {
        let cfg = EncoderConfig::new()
            .bitrate(openh264::encoder::BitRate::from_bps(bitrate_bps))
            .max_frame_rate(openh264::encoder::FrameRate::from_hz(fps));
        let inner = Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg)
            .map_err(|e| format!("openh264 encoder: {e}"))?;
        Ok(Self {
            inner,
            width,
            height,
        })
    }

    pub fn force_intra(&mut self) {
        self.inner.force_intra_frame();
    }

    /// Encodes one RGB24 frame into an Annex B H.264 access unit.
    pub fn encode_rgb(&mut self, rgb: &[u8]) -> Result<(Vec<u8>, bool), String> {
        let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(rgb, (self.width, self.height)));
        let bs = self
            .inner
            .encode(&yuv)
            .map_err(|e| format!("openh264 encode: {e}"))?;
        let keyframe = matches!(
            bs.frame_type(),
            openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I
        );
        Ok((bs.to_vec(), keyframe))
    }
}

/// Generates a lightweight animated 720p RGB test card frame for native
/// cross-platform self-testing when no OS screen capture backend is attached.
pub fn render_status_frame(width: usize, height: usize, tick: u64) -> Vec<u8> {
    let mut rgb = vec![0u8; width * height * 3];
    let bar_x = ((tick * 10) as usize) % width.max(1);
    for y in 0..height {
        let row = y * width * 3;
        let gy = ((y * 120) / height.max(1)) as u8;
        for x in 0..width {
            let idx = row + x * 3;
            let gx = ((x * 160) / width.max(1)) as u8;
            let on_bar = x.abs_diff(bar_x) < 16;
            if on_bar {
                rgb[idx] = 255;
                rgb[idx + 1] = 214;
                rgb[idx + 2] = 10;
            } else {
                rgb[idx] = 14 + (gx / 4);
                rgb[idx + 1] = 24 + gy;
                rgb[idx + 2] = 44 + gx;
            }
        }
    }
    rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_h264_frame_to_rgb() {
        let (w, h) = (320, 180);
        let mut enc = PortableH264Encoder::new(w, h, 800_000, 30.0).expect("encoder");
        let mut dec = VideoDecoder::new().expect("decoder");

        let src = render_status_frame(w, h, 5);
        enc.force_intra();
        let (annex_b, is_kf) = enc.encode_rgb(&src).expect("encode");
        assert!(is_kf);
        assert!(!annex_b.is_empty());

        let frame = dec.decode(&annex_b).expect("decoded rgb frame");
        assert_eq!(frame.width, w as u32);
        assert_eq!(frame.height, h as u32);
        assert_eq!(frame.rgb.len(), w * h * 3);
    }
}
