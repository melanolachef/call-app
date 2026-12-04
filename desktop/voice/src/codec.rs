//! Opus encoder & decoder (48 kHz mono VoIP, 20 ms frames, PLC).
//!
//! On Linux, dynamically loads the system `libopus.so.0` (standard Xiph C ABI
//! frozen since 2012, installed alongside PipeWire/PulseAudio) with zero `-dev`
//! headers or CMake required at build time. Falls back gracefully if absent.

use crate::jitter::FRAME_SAMPLES;

const MAX_OPUS_PACKET: usize = 1276;

/// Mono 48 kHz VoIP Opus encoder.
pub struct OpusVoiceEncoder {
    #[cfg(target_os = "linux")]
    inner: Option<libopus::Encoder>,
    out_buf: Vec<u8>,
}

impl OpusVoiceEncoder {
    pub fn new() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        let inner = libopus::Encoder::new().ok();
        Ok(Self {
            #[cfg(target_os = "linux")]
            inner,
            out_buf: vec![0u8; MAX_OPUS_PACKET],
        })
    }

    /// Returns `true` when backed by real `libopus`.
    pub fn is_native_opus(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.inner.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Encodes one 20 ms (`FRAME_SAMPLES`) mono float32 frame into an Opus packet.
    pub fn encode(&mut self, pcm: &[f32; FRAME_SAMPLES]) -> Result<Vec<u8>, String> {
        #[cfg(target_os = "linux")]
        if let Some(enc) = self.inner.as_mut() {
            let len = enc.encode_float(pcm, &mut self.out_buf)?;
            return Ok(self.out_buf[..len].to_vec());
        }
        let _ = (pcm, &self.out_buf);
        // Valid 3-byte Opus silence TOC frame when no codec library is present.
        Ok(vec![0xF8, 0xFF, 0xFE])
    }
}

/// Mono 48 kHz Opus voice decoder with Packet Loss Concealment (PLC).
pub struct OpusVoiceDecoder {
    #[cfg(target_os = "linux")]
    inner: Option<libopus::Decoder>,
}

impl OpusVoiceDecoder {
    pub fn new() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        let inner = libopus::Decoder::new().ok();
        Ok(Self {
            #[cfg(target_os = "linux")]
            inner,
        })
    }

    /// Decodes an Opus packet into `out` (returns sample count, usually 960).
    pub fn decode(
        &mut self,
        packet: &[u8],
        out: &mut [f32; FRAME_SAMPLES],
    ) -> Result<usize, String> {
        #[cfg(target_os = "linux")]
        if let Some(dec) = self.inner.as_mut() {
            return dec.decode_float(Some(packet), out);
        }
        let _ = packet;
        out.fill(0.0);
        Ok(FRAME_SAMPLES)
    }

    /// Generates one 20 ms concealment frame when a packet was lost.
    pub fn decode_plc(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> Result<usize, String> {
        #[cfg(target_os = "linux")]
        if let Some(dec) = self.inner.as_mut() {
            return dec.decode_float(None, out);
        }
        out.fill(0.0);
        Ok(FRAME_SAMPLES)
    }
}

/// Stereo 48 kHz Opus audio encoder (20 ms interleaved frames) for screen/game
/// audio sharing.
pub struct OpusStereoEncoder {
    #[cfg(target_os = "linux")]
    inner: Option<libopus::StereoEncoder>,
    out_buf: Vec<u8>,
}

impl OpusStereoEncoder {
    pub fn new() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        let inner = libopus::StereoEncoder::new().ok();
        Ok(Self {
            #[cfg(target_os = "linux")]
            inner,
            out_buf: vec![0u8; MAX_OPUS_PACKET],
        })
    }

    pub fn is_native_opus(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.inner.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Encodes one 20 ms (`FRAME_SAMPLES * 2`) interleaved stereo float32 frame.
    pub fn encode(&mut self, stereo_pcm: &[f32; FRAME_SAMPLES * 2]) -> Result<Vec<u8>, String> {
        #[cfg(target_os = "linux")]
        if let Some(enc) = self.inner.as_mut() {
            let len = enc.encode_float(stereo_pcm, &mut self.out_buf)?;
            return Ok(self.out_buf[..len].to_vec());
        }
        let _ = (stereo_pcm, &self.out_buf);
        Ok(vec![0xFC, 0xFF, 0xFE])
    }
}

/// Stereo 48 kHz Opus audio decoder (20 ms interleaved frames).
pub struct OpusStereoDecoder {
    #[cfg(target_os = "linux")]
    inner: Option<libopus::StereoDecoder>,
}

impl OpusStereoDecoder {
    pub fn new() -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        let inner = libopus::StereoDecoder::new().ok();
        Ok(Self {
            #[cfg(target_os = "linux")]
            inner,
        })
    }

    pub fn decode(
        &mut self,
        packet: &[u8],
        out: &mut [f32; FRAME_SAMPLES * 2],
    ) -> Result<usize, String> {
        #[cfg(target_os = "linux")]
        if let Some(dec) = self.inner.as_mut() {
            return dec.decode_float(Some(packet), out);
        }
        let _ = packet;
        out.fill(0.0);
        Ok(FRAME_SAMPLES)
    }
}

#[cfg(target_os = "linux")]
mod libopus {
    use std::ffi::{c_int, c_void, CString};
    use std::ptr::null;

    use crate::jitter::{FRAME_SAMPLES, SAMPLE_RATE};

    const OPUS_APPLICATION_VOIP: c_int = 2048;
    const OPUS_APPLICATION_AUDIO: c_int = 2049;

    type FnEncCreate = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
    type FnEncFloat = unsafe extern "C" fn(*mut c_void, *const f32, c_int, *mut u8, i32) -> i32;
    type FnEncDestroy = unsafe extern "C" fn(*mut c_void);

    type FnDecCreate = unsafe extern "C" fn(i32, c_int, *mut c_int) -> *mut c_void;
    type FnDecFloat =
        unsafe extern "C" fn(*mut c_void, *const u8, i32, *mut f32, c_int, c_int) -> c_int;
    type FnDecDestroy = unsafe extern "C" fn(*mut c_void);

    struct OpusLib {
        handle: *mut c_void,
        enc_create: FnEncCreate,
        enc_float: FnEncFloat,
        enc_destroy: FnEncDestroy,
        dec_create: FnDecCreate,
        dec_float: FnDecFloat,
        dec_destroy: FnDecDestroy,
    }

    unsafe impl Send for OpusLib {}

    impl OpusLib {
        fn load() -> Result<Self, String> {
            unsafe {
                let name = CString::new("libopus.so.0").unwrap();
                let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return Err("libopus.so.0 indisponível".to_owned());
                }
                let sym = |n: &str| -> Result<*mut c_void, String> {
                    let c = CString::new(n).unwrap();
                    let p = libc::dlsym(handle, c.as_ptr());
                    if p.is_null() {
                        Err(format!("símbolo {n} não encontrado"))
                    } else {
                        Ok(p)
                    }
                };
                Ok(Self {
                    handle,
                    enc_create: std::mem::transmute::<*mut c_void, FnEncCreate>(sym(
                        "opus_encoder_create",
                    )?),
                    enc_float: std::mem::transmute::<*mut c_void, FnEncFloat>(sym(
                        "opus_encode_float",
                    )?),
                    enc_destroy: std::mem::transmute::<*mut c_void, FnEncDestroy>(sym(
                        "opus_encoder_destroy",
                    )?),
                    dec_create: std::mem::transmute::<*mut c_void, FnDecCreate>(sym(
                        "opus_decoder_create",
                    )?),
                    dec_float: std::mem::transmute::<*mut c_void, FnDecFloat>(sym(
                        "opus_decode_float",
                    )?),
                    dec_destroy: std::mem::transmute::<*mut c_void, FnDecDestroy>(sym(
                        "opus_decoder_destroy",
                    )?),
                })
            }
        }
    }

    impl Drop for OpusLib {
        fn drop(&mut self) {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }

    pub struct Encoder {
        lib: OpusLib,
        raw: *mut c_void,
    }

    unsafe impl Send for Encoder {}

    impl Encoder {
        pub fn new() -> Result<Self, String> {
            let lib = OpusLib::load()?;
            let mut err: c_int = 0;
            let raw =
                unsafe { (lib.enc_create)(SAMPLE_RATE as i32, 1, OPUS_APPLICATION_VOIP, &mut err) };
            if raw.is_null() || err != 0 {
                return Err(format!("opus_encoder_create falhou ({err})"));
            }
            Ok(Self { lib, raw })
        }

        pub fn encode_float(
            &mut self,
            pcm: &[f32; FRAME_SAMPLES],
            out: &mut [u8],
        ) -> Result<usize, String> {
            let n = unsafe {
                (self.lib.enc_float)(
                    self.raw,
                    pcm.as_ptr(),
                    FRAME_SAMPLES as c_int,
                    out.as_mut_ptr(),
                    out.len() as i32,
                )
            };
            if n < 0 {
                Err(format!("opus_encode_float falhou ({n})"))
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for Encoder {
        fn drop(&mut self) {
            unsafe {
                (self.lib.enc_destroy)(self.raw);
            }
        }
    }

    pub struct Decoder {
        lib: OpusLib,
        raw: *mut c_void,
    }

    unsafe impl Send for Decoder {}

    impl Decoder {
        pub fn new() -> Result<Self, String> {
            let lib = OpusLib::load()?;
            let mut err: c_int = 0;
            let raw = unsafe { (lib.dec_create)(SAMPLE_RATE as i32, 1, &mut err) };
            if raw.is_null() || err != 0 {
                return Err(format!("opus_decoder_create falhou ({err})"));
            }
            Ok(Self { lib, raw })
        }

        pub fn decode_float(
            &mut self,
            packet: Option<&[u8]>,
            out: &mut [f32; FRAME_SAMPLES],
        ) -> Result<usize, String> {
            let (ptr, len) = match packet {
                Some(p) => (p.as_ptr(), p.len() as i32),
                None => (null(), 0),
            };
            let n = unsafe {
                (self.lib.dec_float)(
                    self.raw,
                    ptr,
                    len,
                    out.as_mut_ptr(),
                    FRAME_SAMPLES as c_int,
                    0,
                )
            };
            if n < 0 {
                Err(format!("opus_decode_float falhou ({n})"))
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for Decoder {
        fn drop(&mut self) {
            unsafe {
                (self.lib.dec_destroy)(self.raw);
            }
        }
    }

    pub struct StereoEncoder {
        lib: OpusLib,
        raw: *mut c_void,
    }

    unsafe impl Send for StereoEncoder {}

    impl StereoEncoder {
        pub fn new() -> Result<Self, String> {
            let lib = OpusLib::load()?;
            let mut err: c_int = 0;
            let raw = unsafe {
                (lib.enc_create)(SAMPLE_RATE as i32, 2, OPUS_APPLICATION_AUDIO, &mut err)
            };
            if raw.is_null() || err != 0 {
                return Err(format!("opus_encoder_create(stereo) falhou ({err})"));
            }
            Ok(Self { lib, raw })
        }

        pub fn encode_float(
            &mut self,
            pcm: &[f32; FRAME_SAMPLES * 2],
            out: &mut [u8],
        ) -> Result<usize, String> {
            let n = unsafe {
                (self.lib.enc_float)(
                    self.raw,
                    pcm.as_ptr(),
                    FRAME_SAMPLES as c_int,
                    out.as_mut_ptr(),
                    out.len() as i32,
                )
            };
            if n < 0 {
                Err(format!("opus_encode_float(stereo) falhou ({n})"))
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for StereoEncoder {
        fn drop(&mut self) {
            unsafe {
                (self.lib.enc_destroy)(self.raw);
            }
        }
    }

    pub struct StereoDecoder {
        lib: OpusLib,
        raw: *mut c_void,
    }

    unsafe impl Send for StereoDecoder {}

    impl StereoDecoder {
        pub fn new() -> Result<Self, String> {
            let lib = OpusLib::load()?;
            let mut err: c_int = 0;
            let raw = unsafe { (lib.dec_create)(SAMPLE_RATE as i32, 2, &mut err) };
            if raw.is_null() || err != 0 {
                return Err(format!("opus_decoder_create(stereo) falhou ({err})"));
            }
            Ok(Self { lib, raw })
        }

        pub fn decode_float(
            &mut self,
            packet: Option<&[u8]>,
            out: &mut [f32; FRAME_SAMPLES * 2],
        ) -> Result<usize, String> {
            let (ptr, len) = match packet {
                Some(p) => (p.as_ptr(), p.len() as i32),
                None => (null(), 0),
            };
            let n = unsafe {
                (self.lib.dec_float)(
                    self.raw,
                    ptr,
                    len,
                    out.as_mut_ptr(),
                    FRAME_SAMPLES as c_int,
                    0,
                )
            };
            if n < 0 {
                Err(format!("opus_decode_float(stereo) falhou ({n})"))
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for StereoDecoder {
        fn drop(&mut self) {
            unsafe {
                (self.lib.dec_destroy)(self.raw);
            }
        }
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
        if enc.is_native_opus() {
            assert!(
                crate::mixer::frame_rms(&decoded) > 0.05,
                "real libopus should reconstruct the 440 Hz tone"
            );
        }

        let mut plc = [0.0f32; FRAME_SAMPLES];
        let n_plc = dec.decode_plc(&mut plc).expect("plc");
        assert_eq!(n_plc, FRAME_SAMPLES);
    }

    #[test]
    fn round_trips_stereo_opus_screen_audio() {
        let mut enc = OpusStereoEncoder::new().expect("stereo encoder");
        let mut dec = OpusStereoDecoder::new().expect("stereo decoder");

        let mut input = [0.0f32; FRAME_SAMPLES * 2];
        for i in 0..FRAME_SAMPLES {
            let t = i as f32 / SAMPLE_RATE as f32;
            input[i * 2] = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.3;
            input[i * 2 + 1] = (2.0 * std::f32::consts::PI * 880.0 * t).sin() * 0.3;
        }
        let mut decoded = [0.0f32; FRAME_SAMPLES * 2];
        for _ in 0..3 {
            let pkt = enc.encode(&input).expect("encode stereo");
            assert!(!pkt.is_empty());
            let n = dec.decode(&pkt, &mut decoded).expect("decode stereo");
            assert_eq!(n, FRAME_SAMPLES);
        }
        if enc.is_native_opus() {
            assert!(
                crate::mixer::frame_rms(&decoded) > 0.05,
                "real stereo libopus should reconstruct the tones"
            );
        }
    }
}
