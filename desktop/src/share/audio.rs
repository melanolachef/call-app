//! Native screen-share audio capture (Windows WASAPI Process Loopback) and
//! pure-Rust stereo Opus encoding (`rusty-opus`, 48 kHz, 20 ms frames).
//!
//! - When sharing a **window**, WASAPI Process Loopback runs with
//!   `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` on the window's PID,
//!   so viewers hear *only* that game/app (no call voices, no background music).
//! - When sharing a **monitor**, it runs with
//!   `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` on CPX Call's own PID,
//!   capturing all system audio while excluding the app (and its WebView2 child
//!   processes) at the Windows kernel level — zero call echo.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use cpx_rtc::AudioPacket;
use rusty_opus::{Application, OpusEncoder};

use super::CaptureTarget;

/// WebRTC Opus clock rate (48 kHz).
pub const SAMPLE_RATE: i32 = 48_000;
/// Interleaved stereo channels.
pub const CHANNELS: usize = 2;
/// 20 ms per Opus frame at 48 kHz (960 samples per channel).
pub const FRAME_SAMPLES: usize = 960;
/// Interleaved floats per 20 ms stereo frame.
pub const FRAME_FLOATS: usize = FRAME_SAMPLES * CHANNELS;
/// Target bitrate for stereo game/video audio (128 kbps).
pub const OPUS_BITRATE_BPS: i32 = 128_000;
/// Maximum Opus packet size for a 20 ms frame.
const MAX_OPUS_PACKET: usize = 1500;

/// Which Windows process tree to include or exclude in WASAPI Process Loopback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioTarget {
    /// Capture only this PID and its child processes (per-app isolation).
    ProcessInclude(u32),
    /// Capture all system audio except this PID and its child processes (anti-echo).
    ProcessExclude(u32),
}

/// Resolves the appropriate WASAPI Process Loopback target for a video capture
/// target. Windows isolate their own PID tree; monitors exclude CPX Call's PID.
#[cfg(windows)]
pub fn audio_target_for(target: CaptureTarget) -> AudioTarget {
    let own_pid = std::process::id();
    if let CaptureTarget::Window(hwnd_raw) = target {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(HWND(hwnd_raw as *mut c_void), Some(&mut pid));
        }
        if pid != 0 && pid != own_pid {
            return AudioTarget::ProcessInclude(pid);
        }
    }
    AudioTarget::ProcessExclude(own_pid)
}

#[cfg(not(windows))]
pub fn audio_target_for(_target: CaptureTarget) -> AudioTarget {
    AudioTarget::ProcessExclude(std::process::id())
}

/// Buffers arbitrary-sized stereo 48 kHz float PCM chunks into exact 20 ms
/// (`FRAME_SAMPLES`) frames, encodes them to Opus via `rusty-opus`, and emits
/// [`AudioPacket`]s with a monotonic 48 kHz RTP clock.
pub struct OpusFramer {
    encoder: OpusEncoder,
    pending: Vec<f32>,
    out_buf: [u8; MAX_OPUS_PACKET],
    rtp_time_48khz: u64,
    muted: Arc<AtomicBool>,
}

impl OpusFramer {
    pub fn new(muted: Arc<AtomicBool>) -> Result<Self, String> {
        let mut encoder = OpusEncoder::new(SAMPLE_RATE, CHANNELS, Application::Audio)
            .map_err(|e| format!("não deu para iniciar o encoder Opus: {e:?}"))?;
        encoder.bitrate_bps = OPUS_BITRATE_BPS;
        Ok(Self {
            encoder,
            pending: Vec::with_capacity(FRAME_FLOATS * 4),
            out_buf: [0u8; MAX_OPUS_PACKET],
            rtp_time_48khz: 0,
            muted,
        })
    }

    /// Pushes interleaved stereo `f32` samples (clamped to `[-1.0, 1.0]`) and
    /// invokes `on_packet` for every complete 20 ms Opus frame.
    pub fn push_interleaved(
        &mut self,
        samples: &[f32],
        now: Instant,
        mut on_packet: impl FnMut(AudioPacket),
    ) {
        self.pending
            .extend(samples.iter().map(|&s| s.clamp(-1.0, 1.0)));
        self.drain_frames(now, &mut on_packet);
    }

    /// Pushes `frames` silent stereo frames (used when WASAPI sets
    /// `AUDCLNT_BUFFERFLAGS_SILENT`).
    pub fn push_silence(
        &mut self,
        frames: usize,
        now: Instant,
        mut on_packet: impl FnMut(AudioPacket),
    ) {
        let count = frames.saturating_mul(CHANNELS);
        self.pending.resize(self.pending.len() + count, 0.0);
        self.drain_frames(now, &mut on_packet);
    }

    fn drain_frames(&mut self, now: Instant, on_packet: &mut impl FnMut(AudioPacket)) {
        let is_muted = self.muted.load(Ordering::Relaxed);
        let mut offset = 0;
        while self.pending.len().saturating_sub(offset) >= FRAME_FLOATS {
            let frame = &self.pending[offset..offset + FRAME_FLOATS];
            let rtp = self.rtp_time_48khz;
            self.rtp_time_48khz = self.rtp_time_48khz.wrapping_add(FRAME_SAMPLES as u64);
            offset += FRAME_FLOATS;

            if is_muted {
                continue;
            }
            if let Ok(len @ 1..) = self.encoder.encode(frame, FRAME_SAMPLES, &mut self.out_buf) {
                on_packet(AudioPacket {
                    data: Arc::from(&self.out_buf[..len]),
                    captured: now,
                    rtp_time_48khz: rtp,
                });
            }
        }
        if offset > 0 {
            self.pending.drain(..offset);
        }
    }
}

#[cfg(windows)]
#[allow(unused_imports)] // examples/captura.rs doesn't use AudioCapturer
pub use win::AudioCapturer;

#[cfg(windows)]
mod win {
    use std::mem::{size_of, ManuallyDrop};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use cpx_rtc::AudioPacket;
    use windows::core::{implement, IUnknown, Interface, Ref, HRESULT, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, E_NOINTERFACE, HANDLE};
    use windows::Win32::Media::Audio::{
        ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
        IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
        IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
        AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        WAVEFORMATEX,
    };
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, IAgileObject, IAgileObject_Impl, BLOB, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::Win32::System::Variant::VT_BLOB;

    use super::{AudioTarget, OpusFramer, CHANNELS, SAMPLE_RATE};

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    /// 20 ms buffer in 100 ns units (WASAPI `REFERENCE_TIME`).
    const BUFFER_DURATION_100NS: i64 = 200_000;

    #[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
    struct ActivationHandler {
        tx: Mutex<Option<Sender<windows::core::Result<IAudioClient>>>>,
    }

    impl IAgileObject_Impl for ActivationHandler_Impl {}

    impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
        fn ActivateCompleted(
            &self,
            activateoperation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let result = (|| -> windows::core::Result<IAudioClient> {
                let op = activateoperation.ok()?;
                let mut hr = HRESULT(0);
                let mut unk: Option<IUnknown> = None;
                unsafe { op.GetActivateResult(&mut hr, &mut unk)? };
                hr.ok()?;
                let unk = unk.ok_or_else(|| windows::core::Error::from(E_NOINTERFACE))?;
                unk.cast::<IAudioClient>()
            })();
            if let Some(tx) = self.tx.lock().ok().and_then(|mut g| g.take()) {
                let _ = tx.send(result);
            }
            Ok(())
        }
    }

    /// Running WASAPI Process Loopback capture + Opus encoder thread.
    /// Dropping it stops the capture cleanly.
    pub struct AudioCapturer {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl AudioCapturer {
        /// Starts WASAPI Process Loopback capture for `target`, encoding stereo
        /// 48 kHz Opus packets and passing them to `on_packet`. Fails cleanly
        /// on Windows builds older than Windows 10 2004 (build 20348) that do
        /// not support Process Loopback.
        pub fn start(
            target: AudioTarget,
            muted: Arc<AtomicBool>,
            on_packet: impl FnMut(AudioPacket) + Send + 'static,
        ) -> Result<Self, String> {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("cpx-audio-share".to_owned())
                .spawn(move || run_wasapi(target, muted, thread_stop, ready_tx, on_packet))
                .map_err(|e| format!("não deu para iniciar a thread de áudio: {e}"))?;
            match ready_rx.recv_timeout(Duration::from_secs(4)) {
                Ok(Ok(())) => Ok(Self {
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(err)) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err(err)
                }
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = thread.join();
                    Err("tempo esgotado ao ativar a captura de áudio".to_owned())
                }
            }
        }
    }

    impl Drop for AudioCapturer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct EventGuard(HANDLE);
    impl Drop for EventGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn activate_process_loopback(target: AudioTarget) -> Result<IAudioClient, String> {
        let (pid, mode) = match target {
            AudioTarget::ProcessInclude(pid) => {
                (pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)
            }
            AudioTarget::ProcessExclude(pid) => {
                (pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)
            }
        };
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: mode,
                },
            },
        };
        // Wrap `PROPVARIANT` in `ManuallyDrop` so `PROPVARIANT::drop` does NOT
        // invoke `PropVariantClear` -> `CoTaskMemFree` on our stack-allocated `params`
        // (which causes an immediate `STATUS_HEAP_CORRUPTION` crash on Windows).
        let prop = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS)
                                .cast::<u8>(),
                        },
                    },
                }),
            },
        });

        let (tx, rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
            tx: Mutex::new(Some(tx)),
        }
        .into();

        // Keep `op`, `prop` and `params` alive until the completion callback fires.
        let op = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&*prop),
                &handler,
            )
            .map_err(|e| format!("WASAPI Process Loopback indisponível: {}", e.message()))?
        };
        let client = rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| "WASAPI Process Loopback não respondeu".to_owned())?
            .map_err(|e| format!("não deu para ativar o áudio isolado: {}", e.message()));
        drop(op);
        client
    }

    fn run_wasapi(
        target: AudioTarget,
        muted: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        ready: Sender<Result<(), String>>,
        mut on_packet: impl FnMut(AudioPacket),
    ) {
        let co_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com = ComGuard(co_hr.is_ok());

        let mut framer = match OpusFramer::new(muted) {
            Ok(f) => f,
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };

        let client = match activate_process_loopback(target) {
            Ok(c) => c,
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };

        let bytes_per_frame = (CHANNELS * size_of::<f32>()) as u16;
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * u32::from(bytes_per_frame),
            nBlockAlign: bytes_per_frame,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

        let setup = (|| -> windows::core::Result<(EventGuard, IAudioCaptureClient)> {
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    BUFFER_DURATION_100NS,
                    0,
                    &wfx,
                    None,
                )?;
                let event = EventGuard(CreateEventW(None, false, false, PCWSTR::null())?);
                client.SetEventHandle(event.0)?;
                let capture: IAudioCaptureClient = client.GetService()?;
                client.Start()?;
                Ok((event, capture))
            }
        })();

        let (event, capture) = match setup {
            Ok(pair) => pair,
            Err(err) => {
                let _ = ready.send(Err(format!(
                    "não deu para iniciar captura de áudio WASAPI: {}",
                    err.message()
                )));
                return;
            }
        };

        let _ = ready.send(Ok(()));

        let silent_flag = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        while !stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = WaitForSingleObject(event.0, 20);
            }
            loop {
                let next_frames = match unsafe { capture.GetNextPacketSize() } {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if next_frames == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut buf_flags = 0u32;
                if unsafe {
                    capture
                        .GetBuffer(&mut data_ptr, &mut num_frames, &mut buf_flags, None, None)
                        .is_err()
                } {
                    break;
                }
                let now = Instant::now();
                if num_frames > 0 {
                    if (buf_flags & silent_flag) != 0 || data_ptr.is_null() {
                        framer.push_silence(num_frames as usize, now, &mut on_packet);
                    } else {
                        let sample_count = num_frames as usize * CHANNELS;
                        let samples = unsafe {
                            std::slice::from_raw_parts(data_ptr.cast::<f32>(), sample_count)
                        };
                        framer.push_interleaved(samples, now, &mut on_packet);
                    }
                }
                let _ = unsafe { capture.ReleaseBuffer(num_frames) };
            }
        }
        let _ = unsafe { client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_opus::OpusDecoder;

    #[test]
    fn encodes_stereo_pcm_into_decodable_opus_frames() {
        let muted = Arc::new(AtomicBool::new(false));
        let mut framer = OpusFramer::new(muted.clone()).expect("create opus framer");
        let mut packets = Vec::new();
        let now = Instant::now();

        // Feed 3 frames (60 ms) of a 440 Hz stereo sine wave in irregular chunks.
        let total_frames = FRAME_SAMPLES * 3;
        let mut pcm = Vec::with_capacity(total_frames * CHANNELS);
        for i in 0..total_frames {
            let t = i as f32 / SAMPLE_RATE as f32;
            let s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.4;
            pcm.push(s);
            pcm.push(s * 0.8);
        }
        for chunk in pcm.chunks(480) {
            framer.push_interleaved(chunk, now, |p| packets.push(p));
        }

        assert_eq!(packets.len(), 3);
        assert_eq!(packets[0].rtp_time_48khz, 0);
        assert_eq!(packets[1].rtp_time_48khz, 960);
        assert_eq!(packets[2].rtp_time_48khz, 1920);

        let mut decoder = OpusDecoder::new(SAMPLE_RATE, CHANNELS).expect("create decoder");
        let mut decoded = vec![0.0f32; FRAME_FLOATS];
        let mut energy = 0.0f32;
        for pkt in &packets {
            let n = decoder
                .decode(&pkt.data, FRAME_SAMPLES, &mut decoded)
                .expect("decode opus packet");
            assert_eq!(n, FRAME_SAMPLES);
            energy += decoded.iter().map(|s| s * s).sum::<f32>();
        }
        assert!(energy > 1.0, "decoded Opus stereo tone should carry energy");

        // Muting skips packet emission while keeping RTP clock advancing.
        muted.store(true, Ordering::Relaxed);
        let before = packets.len();
        framer.push_silence(FRAME_SAMPLES, now, |p| packets.push(p));
        assert_eq!(packets.len(), before);
        muted.store(false, Ordering::Relaxed);
        framer.push_silence(FRAME_SAMPLES, now, |p| packets.push(p));
        assert_eq!(packets.len(), before + 1);
        assert_eq!(packets.last().unwrap().rtp_time_48khz, 960 * 4);
    }
}
