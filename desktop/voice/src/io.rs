//! Cross-platform real-time audio I/O (48 kHz float32, 20 ms frames).
//!
//! On Linux, dynamically loads `libpulse-simple.so.0` at runtime (works with
//! both PipeWire-Pulse and PulseAudio with zero `-dev` headers at compile time).
//! Falls back gracefully to a silent [`NullAudio`] backend in headless tests.

use crate::jitter::FRAME_SAMPLES;

/// Audio capture device delivering 20 ms mono 48 kHz float32 frames.
pub trait AudioInput: Send {
    /// Reads `FRAME_SAMPLES` mono float32 samples into `out`. Returns `false`
    /// if the device closed.
    fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool;
}

/// Audio playback device accepting 20 ms interleaved stereo 48 kHz float32 frames.
pub trait AudioOutput: Send {
    fn write_frame(&mut self, stereo: &[f32; FRAME_SAMPLES * 2]) -> bool;
}

/// Stereo capture device delivering 20 ms interleaved stereo 48 kHz float32 frames
/// (used for Linux PipeWire/PulseAudio desktop/game audio loopback).
pub trait StereoAudioInput: Send {
    fn read_stereo_frame(&mut self, out: &mut [f32; FRAME_SAMPLES * 2]) -> bool;
}

/// Silent no-op audio backend used in tests or when no audio daemon exists.
pub struct NullAudio;

impl AudioInput for NullAudio {
    fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool {
        out.fill(0.0);
        std::thread::sleep(std::time::Duration::from_millis(20));
        true
    }
}

impl AudioOutput for NullAudio {
    fn write_frame(&mut self, _stereo: &[f32; FRAME_SAMPLES * 2]) -> bool {
        true
    }
}

/// Opens the best available OS audio capture device (PulseAudio/PipeWire on
/// Linux; falls back to `NullAudio` when unavailable).
pub fn open_default_input() -> Result<Box<dyn AudioInput>, String> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(input) = pulse::PulseStream::open_record("CPX Call", "Microfone") {
            return Ok(Box::new(input));
        }
    }
    Ok(Box::new(NullAudio))
}

/// Opens the best available OS audio playback device (PulseAudio/PipeWire on
/// Linux; falls back to `NullAudio` when unavailable).
pub fn open_default_output() -> Result<Box<dyn AudioOutput>, String> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(output) = pulse::PulseStream::open_playback("CPX Call", "Voz e tela") {
            return Ok(Box::new(output));
        }
    }
    Ok(Box::new(NullAudio))
}

/// Opens the system desktop/game audio loopback monitor (stereo 48 kHz float32).
///
/// On Linux, queries the default PipeWire/PulseAudio sink via `pactl` and opens
/// its `<sink>.monitor` source through `libpulse-simple.so.0`.
pub fn open_system_audio_monitor() -> Result<Box<dyn StereoAudioInput>, String> {
    #[cfg(target_os = "linux")]
    {
        let monitor = pulse::default_sink_monitor()?;
        let stream = pulse::PulseStream::open_record_stereo(
            "CPX Call",
            "Som da tela",
            Some(monitor.as_str()),
        )?;
        Ok(Box::new(stream))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("captura de som da tela ainda não implementada neste sistema".to_owned())
    }
}

#[cfg(target_os = "linux")]
mod pulse {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::ptr::null;

    use crate::jitter::{FRAME_SAMPLES, SAMPLE_RATE};

    use super::{AudioInput, AudioOutput, StereoAudioInput};

    /// Resolves the PulseAudio / PipeWire-Pulse monitor source name for the
    /// default output sink (e.g. `alsa_output.pci-0000_00_1f.3.analog-stereo.monitor`).
    pub fn default_sink_monitor() -> Result<String, String> {
        if let Ok(out) = std::process::Command::new("pactl")
            .arg("get-default-sink")
            .output()
        {
            if out.status.success() {
                let sink = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !sink.is_empty() && !sink.starts_with("@") {
                    return Ok(format!("{sink}.monitor"));
                }
            }
        }
        if let Ok(out) = std::process::Command::new("pactl").arg("info").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    if let Some(rest) = line.strip_prefix("Default Sink:") {
                        let sink = rest.trim();
                        if !sink.is_empty() {
                            return Ok(format!("{sink}.monitor"));
                        }
                    }
                }
            }
        }
        Err("não foi possível descobrir o monitor de áudio do sistema (pactl)".to_owned())
    }

    const PA_STREAM_PLAYBACK: c_int = 1;
    const PA_STREAM_RECORD: c_int = 2;
    const PA_SAMPLE_FLOAT32LE: c_int = 5;

    #[repr(C)]
    struct PaSampleSpec {
        format: c_int,
        rate: u32,
        channels: u8,
    }

    #[repr(C)]
    struct PaBufferAttr {
        maxlength: u32,
        tlength: u32,
        prebuf: u32,
        minreq: u32,
        fragsize: u32,
    }

    type FnSimpleNew = unsafe extern "C" fn(
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        *const c_char,
        *const PaSampleSpec,
        *const c_void,
        *const PaBufferAttr,
        *mut c_int,
    ) -> *mut c_void;
    type FnSimpleRead = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, *mut c_int) -> c_int;
    type FnSimpleWrite =
        unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
    type FnSimpleFree = unsafe extern "C" fn(*mut c_void);

    struct PulseLib {
        handle: *mut c_void,
        new: FnSimpleNew,
        read: FnSimpleRead,
        write: FnSimpleWrite,
        free: FnSimpleFree,
    }

    unsafe impl Send for PulseLib {}

    impl PulseLib {
        fn load() -> Result<Self, String> {
            unsafe {
                let name = CString::new("libpulse-simple.so.0").unwrap();
                let handle = libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return Err("libpulse-simple.so.0 indisponível".to_owned());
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
                let new: FnSimpleNew = std::mem::transmute(sym("pa_simple_new")?);
                let read: FnSimpleRead = std::mem::transmute(sym("pa_simple_read")?);
                let write: FnSimpleWrite = std::mem::transmute(sym("pa_simple_write")?);
                let free: FnSimpleFree = std::mem::transmute(sym("pa_simple_free")?);
                Ok(Self {
                    handle,
                    new,
                    read,
                    write,
                    free,
                })
            }
        }
    }

    impl Drop for PulseLib {
        fn drop(&mut self) {
            unsafe {
                libc::dlclose(self.handle);
            }
        }
    }

    pub struct PulseStream {
        lib: PulseLib,
        raw: *mut c_void,
    }

    unsafe impl Send for PulseStream {}

    impl PulseStream {
        pub fn open_record(app: &str, desc: &str) -> Result<Self, String> {
            Self::open(app, desc, None, PA_STREAM_RECORD, 1)
        }

        pub fn open_record_stereo(
            app: &str,
            desc: &str,
            device: Option<&str>,
        ) -> Result<Self, String> {
            Self::open(app, desc, device, PA_STREAM_RECORD, 2)
        }

        pub fn open_playback(app: &str, desc: &str) -> Result<Self, String> {
            Self::open(app, desc, None, PA_STREAM_PLAYBACK, 2)
        }

        fn open(
            app: &str,
            desc: &str,
            device: Option<&str>,
            dir: c_int,
            channels: u8,
        ) -> Result<Self, String> {
            let lib = PulseLib::load()?;
            let c_app = CString::new(app).unwrap();
            let c_desc = CString::new(desc).unwrap();
            let c_dev = device.and_then(|d| CString::new(d).ok());
            let spec = PaSampleSpec {
                format: PA_SAMPLE_FLOAT32LE,
                rate: SAMPLE_RATE,
                channels,
            };
            let frame_bytes = (FRAME_SAMPLES * channels as usize * 4) as u32;
            let attr = PaBufferAttr {
                maxlength: u32::MAX,
                tlength: frame_bytes * 2,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: frame_bytes,
            };
            let mut err: c_int = 0;
            let raw = unsafe {
                (lib.new)(
                    null(),
                    c_app.as_ptr(),
                    dir,
                    c_dev.as_ref().map_or(null(), |d| d.as_ptr()),
                    c_desc.as_ptr(),
                    &spec,
                    null(),
                    &attr,
                    &mut err,
                )
            };
            if raw.is_null() {
                return Err(format!("pa_simple_new falhou (código {err})"));
            }
            Ok(Self { lib, raw })
        }
    }

    impl Drop for PulseStream {
        fn drop(&mut self) {
            unsafe {
                (self.lib.free)(self.raw);
            }
        }
    }

    impl AudioInput for PulseStream {
        fn read_frame(&mut self, out: &mut [f32; FRAME_SAMPLES]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.read)(
                    self.raw,
                    out.as_mut_ptr().cast(),
                    std::mem::size_of_val(out),
                    &mut err,
                )
            };
            rc == 0
        }
    }

    impl AudioOutput for PulseStream {
        fn write_frame(&mut self, stereo: &[f32; FRAME_SAMPLES * 2]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.write)(
                    self.raw,
                    stereo.as_ptr().cast(),
                    std::mem::size_of_val(stereo),
                    &mut err,
                )
            };
            rc == 0
        }
    }

    impl StereoAudioInput for PulseStream {
        fn read_stereo_frame(&mut self, out: &mut [f32; FRAME_SAMPLES * 2]) -> bool {
            let mut err: c_int = 0;
            let rc = unsafe {
                (self.lib.read)(
                    self.raw,
                    out.as_mut_ptr().cast(),
                    std::mem::size_of_val(out),
                    &mut err,
                )
            };
            rc == 0
        }
    }
}
