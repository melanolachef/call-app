//! Pure-Rust Opus encoder & decoder (`rusty-opus`, RFC 6716) for 48 kHz mono
//! VoIP (with Packet Loss Concealment) and 48 kHz stereo screen/game audio.
//!
//! Runs identically on Linux, Windows and macOS with zero C/FFI dependencies
//! and runtime SIMD dispatch (AVX2/SSE2/NEON).

use rusty_opus::{Application, OpusDecoder, OpusEncoder};

use crate::jitter::{FRAME_SAMPLES, SAMPLE_RATE};

const MAX_OPUS_PACKET: usize = 1500;
const VOICE_BITRATE_BPS: i32 = 32_000;
const SCREEN_AUDIO_BITRATE_BPS: i32 = 128_000;

/// Mono 48 kHz VoIP Opus encoder.
pub struct OpusVoiceEncoder {
    inner: OpusEncoder,
    out_buf: [u8; MAX_OPUS_PACKET],
}

impl OpusVoiceEncoder {
    pub fn new() -> Result<Self, String> {
        let mut inner = OpusEncoder::new(SAMPLE_RATE as i32, 1, Application::Voip)
            .map_err(|e| format!("opus voice encoder: {e:?}"))?;
        inner.bitrate_bps = VOICE_BITRATE_BPS;
        Ok(Self {
            inner,
            out_buf: [0u8; MAX_OPUS_PACKET],
        })
    }

    /// Always `true`: backed by pure-Rust `rusty-opus` on every platform.
    pub fn is_native_opus(&self) -> bool {
        true
    }

    /// Encodes one 20 ms (`FRAME_SAMPLES`) mono float32 frame into an Opus packet.
    pub fn encode(&mut self, pcm: &[f32; FRAME_SAMPLES]) -> Result<Vec<u8>, String> {
        let len = self
            .inner
            .encode(pcm, FRAME_SAMPLES, &mut self.out_buf)
            .map_err(|e| format!("opus voice encode: {e:?}"))?;
        Ok(self.out_buf[..len].to_vec())
    }
}

/// Mono 48 kHz Opus voice decoder with Packet Loss Concealment (PLC).
pub struct OpusVoiceDecoder {
    inner: OpusDecoder,
}

impl OpusVoiceDecoder {
    pub fn new() -> Result<Self, String> {
        let inner = OpusDecoder::new(SAMPLE_RATE as i32, 1)
            .map_err(|e| format!("opus voice decoder: {e:?}"))?;
        Ok(Self { inner })
    }

    /// Decodes an Opus packet into `out` (returns sample count, usually 960).
    pub fn decode(
        &mut self,
        packet: &[u8],
        out: &mut [f32; FRAME_SAMPLES],
    ) -> Result<usize, String> {
        self.inner
            .decode(packet, FRAME_SAMPLES, out)
            .map_err(|e| format!("opus voice decode: {e:?}"))
    }

    /// Generates one 20 ms concealment frame when a packet was lost.
    pub fn decode_plc(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> Result<usize, String> {
        self.inner
            .decode(&[], FRAME_SAMPLES, out)
            .map_err(|e| format!("opus voice plc: {e:?}"))
    }
}

/// Stereo 48 kHz Opus audio encoder (20 ms interleaved frames) for screen/game
/// audio sharing.
pub struct OpusStereoEncoder {
    inner: OpusEncoder,
    out_buf: [u8; MAX_OPUS_PACKET],
}

impl OpusStereoEncoder {
    pub fn new() -> Result<Self, String> {
        let mut inner = OpusEncoder::new(SAMPLE_RATE as i32, 2, Application::Audio)
            .map_err(|e| format!("opus stereo encoder: {e:?}"))?;
        inner.bitrate_bps = SCREEN_AUDIO_BITRATE_BPS;
        Ok(Self {
            inner,
            out_buf: [0u8; MAX_OPUS_PACKET],
        })
    }

    pub fn is_native_opus(&self) -> bool {
        true
    }

    /// Encodes one 20 ms (`FRAME_SAMPLES * 2`) interleaved stereo float32 frame.
    pub fn encode(&mut self, stereo_pcm: &[f32; FRAME_SAMPLES * 2]) -> Result<Vec<u8>, String> {
        let len = self
            .inner
            .encode(stereo_pcm, FRAME_SAMPLES, &mut self.out_buf)
            .map_err(|e| format!("opus stereo encode: {e:?}"))?;
        Ok(self.out_buf[..len].to_vec())
    }
}

/// Stereo 48 kHz Opus audio decoder (20 ms interleaved frames).
pub struct OpusStereoDecoder {
    inner: OpusDecoder,
}

impl OpusStereoDecoder {
    pub fn new() -> Result<Self, String> {
        let inner = OpusDecoder::new(SAMPLE_RATE as i32, 2)
            .map_err(|e| format!("opus stereo decoder: {e:?}"))?;
        Ok(Self { inner })
    }

    pub fn decode(
        &mut self,
        packet: &[u8],
        out: &mut [f32; FRAME_SAMPLES * 2],
    ) -> Result<usize, String> {
        self.inner
            .decode(packet, FRAME_SAMPLES, out)
            .map_err(|e| format!("opus stereo decode: {e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jitter::SAMPLE_RATE;

    #[test]
    fn round_trips_opus_voice_frame_and_plc() {
        let mut enc = OpusVoiceEncoder::new().expect("create encoder");
        let mut dec = OpusVoiceDecoder::new().expect("create decoder");
        assert!(enc.is_native_opus());

        let mut input = [0.0f32; FRAME_SAMPLES];
        for (i, sample) in input.iter_mut().enumerate() {
            *sample =
                (2.0 * std::f32::consts::PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.25;
        }

        // Encode & decode 3 frames so the encoder's lookahead settles.
        let mut decoded = [0.0f32; FRAME_SAMPLES];
        for _ in 0..3 {
            let pkt = enc.encode(&input).expect("encode");
            assert!(!pkt.is_empty());
            let n = dec.decode(&pkt, &mut decoded).expect("decode");
            assert_eq!(n, FRAME_SAMPLES);
        }
        assert!(
            crate::mixer::frame_rms(&decoded) > 0.05,
            "rusty-opus should reconstruct the 440 Hz tone on every OS"
        );

        let mut plc = [0.0f32; FRAME_SAMPLES];
        let n_plc = dec.decode_plc(&mut plc).expect("plc");
        assert_eq!(n_plc, FRAME_SAMPLES);
    }

    #[test]
    fn round_trips_stereo_opus_screen_audio() {
        let mut enc = OpusStereoEncoder::new().expect("create stereo encoder");
        let mut dec = OpusStereoDecoder::new().expect("create stereo decoder");
        assert!(enc.is_native_opus());

        let mut input = [0.0f32; FRAME_SAMPLES * 2];
        for i in 0..FRAME_SAMPLES {
            let t = i as f32 / SAMPLE_RATE as f32;
            input[i * 2] = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.3;
            input[i * 2 + 1] = (2.0 * std::f32::consts::PI * 660.0 * t).sin() * 0.3;
        }

        let mut decoded = [0.0f32; FRAME_SAMPLES * 2];
        for _ in 0..4 {
            let pkt = enc.encode(&input).expect("encode stereo");
            assert!(!pkt.is_empty());
            let n = dec.decode(&pkt, &mut decoded).expect("decode stereo");
            assert_eq!(n, FRAME_SAMPLES);
        }
        assert!(
            crate::mixer::frame_rms(&decoded) > 0.05,
            "rusty-opus stereo should reconstruct the stereo tone on every OS"
        );
    }
}
